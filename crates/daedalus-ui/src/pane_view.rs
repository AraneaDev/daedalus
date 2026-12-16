mod copy;

use crate::agent_preset::AgentPreset;
use crate::selection::Selection;
pub use copy::CopyAction;
use copy::CopyBuffer;
use daedalus_proto::{
    CursorState, FailureTrace, GridDelta, GridRow, GridSnapshot, HistoryPageBounds, PaneSummary,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

static NEXT_SCROLLBACK_GENERATION: AtomicU64 = AtomicU64::new(1);
// Shared by every pane so a stamp never repeats, even for a pane id that is closed and reopened.
static NEXT_ROW_GENERATION: AtomicU64 = AtomicU64::new(1);
// The daemon caps the typed TerminalScrollback request at 256 rows.
const MAX_HISTORY_PAGE_ROWS: usize = 256;

#[derive(Debug, Clone, Copy)]
enum ScrollbackRequest {
    Offset(u64),
    Anchor(u64),
}

/// Client-side cached terminal state for a single daemon pane.
#[derive(Debug, Clone)]
pub struct PaneViewState {
    pub summary: PaneSummary,
    pub(crate) grid_received: bool,
    pub cursor: CursorState,
    // Anchor animations when the update arrives, even if a different tab is visible.
    image_starts: HashMap<(u32, u64), (Instant, u64)>,
    pub viewport_rows: Vec<GridRow>,
    pub scrollback_len: usize,
    /// Offset of the rows currently displayed.
    pub scroll_offset: usize,
    /// Latest scroll target, including requests awaiting a daemon reply.
    pub requested_scroll_offset: usize,
    pending_scrollback: Option<ScrollbackRequest>,
    history_page: Option<HistoryPageBounds>,
    rendered_rows: Option<usize>,
    live_view_start: usize,
    pub(crate) history_generation: u64,
    pub scrolled_rows: Option<Vec<GridRow>>,
    /// Generation at which each visible row last changed, indexed by visible row.
    row_generations: Vec<u64>,
    /// Newest generation stamped on any row of this pane.
    row_generation: u64,
    pub selection: Option<Selection>,
    copy: Option<CopyBuffer>,
    pub agent_preset: Option<AgentPreset>,
    pub cargo_preset: Option<crate::assignments::CargoPreset>,
    pub last_failure_trace: Option<FailureTrace>,
    pub show_diagnostic: bool,
    pub activity: Option<daedalus_proto::types::TerminalActivity>,
    pub unread_attention: bool,
    pub insight: Option<daedalus_proto::RunnerInsight>,
    pub terminal_modes: daedalus_proto::TerminalModes,
    pub last_seq: u64,
}

impl PaneViewState {
    pub fn grid_dimensions(&self) -> Option<(u16, u16)> {
        self.grid_received
            .then_some((self.summary.cols, self.summary.rows))
    }

    pub(crate) fn agent_launch_preset(summary: &PaneSummary) -> Option<AgentPreset> {
        if summary.role != daedalus_proto::PaneRole::Agent {
            return None;
        }
        summary
            .launch_preset
            .as_deref()
            .and_then(AgentPreset::from_cli_name)
    }

    pub fn from_summary(summary: PaneSummary) -> Self {
        let preset = Self::agent_launch_preset(&summary);
        let cargo_preset = (summary.role == daedalus_proto::PaneRole::Runner)
            .then(|| {
                summary
                    .launch_preset
                    .as_deref()
                    .and_then(crate::assignments::CargoPreset::from_launch_tag)
            })
            .flatten();
        Self {
            summary,
            grid_received: false,
            cursor: CursorState::default(),
            image_starts: HashMap::new(),
            viewport_rows: Vec::new(),
            scrollback_len: 0,
            scroll_offset: 0,
            requested_scroll_offset: 0,
            pending_scrollback: None,
            history_page: None,
            rendered_rows: None,
            live_view_start: 0,
            history_generation: 0,
            scrolled_rows: None,
            row_generations: Vec::new(),
            row_generation: 0,
            selection: None,
            copy: None,
            agent_preset: preset,
            cargo_preset,
            last_failure_trace: None,
            show_diagnostic: false,
            unread_attention: false,
            activity: None,
            insight: None,
            terminal_modes: Default::default(),
            last_seq: 0,
        }
    }

    pub fn tab_indicator(&self, reduced_motion: bool) -> Option<char> {
        if self.unread_attention {
            return Some('●');
        }
        let activity = daedalus_proto::types::PaneTabActivity::from_terminal(
            self.summary.status,
            self.summary.agent_state,
            self.activity.as_ref(),
        );
        activity
            .working_frame
            .map(|frame| if reduced_motion { '•' } else { frame })
    }

    pub fn history_generation(&self) -> u64 {
        self.history_generation
    }

    /// Resets scroll, selection and history paging when saved history was
    /// erased or the terminal switched screens. Entering or leaving the
    /// alternate screen keeps the generation, because the other screen's
    /// history is intact, but the rows on display belong to another screen.
    fn update_history_generation(
        &mut self,
        generation: u64,
        alternate_screen: bool,
        resized: bool,
    ) -> bool {
        if generation == self.history_generation
            && alternate_screen == self.terminal_modes.alternate_screen
        {
            return false;
        }
        self.history_generation = generation;
        // A reflow can retire every physical ID. A complete pinned selection
        // still belongs to the old layout and cannot fetch new rows into it.
        if !(resized
            && alternate_screen == self.terminal_modes.alternate_screen
            && self.in_copy_mode()
            && self.copy_ticket().is_none()
            && self.copy_loss().is_none())
        {
            self.selection = None;
        }
        self.requested_scroll_offset = 0;
        self.scroll_offset = 0;
        self.live_view_start = 0;
        self.pending_scrollback = None;
        self.history_page = None;
        self.scrolled_rows = None;
        self.mark_all_visible_dirty();
        true
    }

    pub(crate) fn image_start(&self, id: u32, revision: u64) -> Option<(Instant, u64)> {
        self.image_starts.get(&(id, revision)).copied()
    }

    fn sync_image_clocks(&mut self, now: Instant) {
        self.image_starts = self
            .viewport_rows
            .iter()
            .chain(self.scrolled_rows.iter().flatten())
            .flat_map(|row| &row.images)
            .filter_map(|image| {
                let animation = image.animation.as_ref()?;
                let key = (image.id, animation.revision);
                // Keep elapsed time separate. A remote animation may predate
                // this machine's monotonic clock.
                let seed = (now, animation.elapsed_ms);
                Some((key, self.image_starts.get(&key).copied().unwrap_or(seed)))
            })
            .collect();
    }

    pub(crate) fn clear_images(&mut self) {
        self.image_starts.clear();
        for row in self
            .viewport_rows
            .iter_mut()
            .chain(self.scrolled_rows.iter_mut().flatten())
        {
            row.images.clear();
        }
        if let Some(copy) = &mut self.copy {
            copy.clear_images();
        }
    }

    /// Replaces the cached viewport with a full `GridSnapshot` and marks all rows dirty.
    /// Returns true when saved history was erased or the screen switched since the last update.
    pub fn apply_snapshot(&mut self, snapshot: GridSnapshot) -> bool {
        let erased = self.update_history_generation(
            snapshot.history_generation,
            snapshot.terminal_modes.alternate_screen,
            (snapshot.cols, snapshot.rows) != (self.summary.cols, self.summary.rows),
        );
        self.grid_received = true;
        self.activity = snapshot.activity;
        self.insight = snapshot.insight;
        self.terminal_modes = snapshot.terminal_modes;
        self.summary.cols = snapshot.cols;
        self.summary.rows = snapshot.rows;
        self.cursor = snapshot.cursor;
        self.last_seq = snapshot.seq;
        self.scrollback_len = snapshot.scrollback_len;
        self.viewport_rows = snapshot.rows_data;
        self.live_view_start = self.live_view_start.min(self.last_live_view_start());
        if self.history_page.take().is_none() {
            self.requested_scroll_offset = self
                .requested_scroll_offset
                .min(self.oldest_history_offset());
        }
        self.scroll_offset = 0;
        self.invalidate_offset_request();
        self.scrolled_rows = None;
        self.sync_image_clocks(Instant::now());
        if erased && self.selection.is_none() {
            self.retire_copy_range();
        }
        self.mark_all_visible_dirty();
        erased
    }

    /// Patches only the rows present in `delta` and records their indices for incremental shaping.
    /// Returns true when saved history was erased or the screen switched since the last update.
    pub fn apply_delta(&mut self, delta: GridDelta) -> bool {
        if (self.last_seq != 0 && delta.seq <= self.last_seq)
            || delta.history_generation < self.history_generation
        {
            return false;
        }
        if delta.insight.as_ref().is_none_or(|i| i.phase != "Failed") {
            self.show_diagnostic = false;
        }
        if delta.activity.as_ref().is_some_and(|next| {
            self.grid_received
                && next.attention_seq > self.activity.as_ref().map_or(0, |old| old.attention_seq)
        }) {
            self.unread_attention = true;
        }
        self.activity = delta.activity;
        self.insight = delta.insight;
        let resized = self.summary.cols != delta.cols || self.summary.rows != delta.rows;
        let erased = self.update_history_generation(
            delta.history_generation,
            delta.terminal_modes.alternate_screen,
            resized,
        );
        if self.terminal_modes.alternate_screen != delta.terminal_modes.alternate_screen {
            self.viewport_rows.clear();
        }
        self.terminal_modes = delta.terminal_modes;
        if let Some(len) = delta.scrollback_len {
            self.scrollback_len = len;
        }
        self.grid_received = true;
        self.summary.cols = delta.cols;
        self.summary.rows = delta.rows;
        self.cursor = delta.cursor;
        self.last_seq = delta.seq;

        let target_rows = delta.rows as usize;
        if self.viewport_rows.len() > target_rows {
            self.viewport_rows.truncate(target_rows);
        }

        let mut images_changed = (resized || erased) && !self.image_starts.is_empty();
        for row in delta.dirty_rows {
            let idx = row.row_index as usize;
            if idx >= self.viewport_rows.len() {
                for fill_idx in self.viewport_rows.len()..=idx {
                    self.viewport_rows.push(GridRow {
                        images: Vec::new(),
                        links: Vec::new(),
                        wraps: false,
                        wrap_column: None,
                        row_index: fill_idx as u16,
                        abs_row: 0,
                        cells: Vec::new(),
                    });
                }
            }
            images_changed |= !row.images.is_empty() || !self.viewport_rows[idx].images.is_empty();
            self.viewport_rows[idx] = row;
            if let Some(visible_index) = idx.checked_sub(self.live_view_start) {
                self.mark_row_dirty(visible_index);
            }
        }

        if resized {
            self.live_view_start = self.live_view_start.min(self.last_live_view_start());
            self.scroll_offset = 0;
            self.history_page = None;
            self.invalidate_offset_request();
            self.scrolled_rows = None;
            self.mark_all_visible_dirty();
        }
        if images_changed {
            self.sync_image_clocks(Instant::now());
        }
        if erased && self.selection.is_none() {
            self.retire_copy_range();
        }
        erased
    }

    pub fn rendered_live_rows(&self) -> usize {
        let rows = usize::from(self.summary.rows).max(1);
        self.rendered_rows.unwrap_or(rows).clamp(1, rows)
    }

    pub fn history_page_rows(&self) -> usize {
        self.rendered_live_rows().min(MAX_HISTORY_PAGE_ROWS)
    }

    fn last_live_view_start(&self) -> usize {
        self.viewport_rows
            .len()
            .saturating_sub(self.rendered_live_rows())
    }

    pub fn follows_live(&self) -> bool {
        self.scroll_offset == 0 && self.live_view_start == 0
    }

    pub fn visible_scroll_distance(&self) -> usize {
        self.scroll_offset
            .saturating_sub(self.history_live_origin())
    }

    pub fn reveal_live_row(&mut self, row: u64) -> bool {
        let Some(idx) = self.viewport_rows.iter().position(|r| r.abs_row == row) else {
            return false;
        };
        let rows = self.rendered_live_rows();
        let start = if idx < rows {
            0
        } else {
            idx.saturating_sub(rows / 2)
                .min(self.last_live_view_start())
        };
        self.set_live_view_start(start);
        true
    }

    pub fn scroll_shifted_live(&mut self, delta: isize) -> isize {
        let previous = self.live_view_start;
        if previous == 0 {
            return delta;
        }
        let start = previous
            .saturating_add_signed(delta.saturating_neg())
            .min(self.last_live_view_start());
        self.set_live_view_start(start);
        if delta > 0 {
            delta.saturating_sub(previous.saturating_sub(start) as isize)
        } else {
            0
        }
    }

    fn set_live_view_start(&mut self, start: usize) {
        self.set_scroll_offset(0);
        if self.live_view_start != start {
            self.live_view_start = start;
            self.mark_all_visible_dirty();
        }
    }

    /// Offset just before entering history when drawing the start of a clipped live grid.
    pub fn history_live_origin(&self) -> usize {
        usize::from(self.summary.rows).saturating_sub(self.history_page_rows())
    }

    fn oldest_history_offset(&self) -> usize {
        if self.scrollback_len == 0 {
            return 0;
        }
        self.scrollback_len
            .saturating_add(self.history_live_origin())
    }

    pub fn set_rendered_size(&mut self, _cols: u16, rows: u16) {
        self.set_rendered_rows(rows);
    }

    pub fn set_rendered_rows(&mut self, rows: u16) {
        let previous_rows = self.rendered_rows;
        let previous_origin = self.history_live_origin();
        self.rendered_rows = Some(usize::from(rows));
        if self.live_view_start > self.last_live_view_start() {
            self.set_live_view_start(self.last_live_view_start());
        }
        let origin = self.history_live_origin();
        if origin != previous_origin && self.requested_scroll_offset > 0 {
            let distance = self.requested_scroll_offset.saturating_sub(previous_origin);
            self.requested_scroll_offset = origin.saturating_add(distance);
            self.scroll_offset = 0;
            // Page navigation bounds belong to the previous request's row count.
            self.history_page = None;
            self.invalidate_offset_request();
            self.scrolled_rows = None;
            self.mark_all_visible_dirty();
        }
        if previous_rows != self.rendered_rows {
            self.reveal_copy_head();
        }
    }

    /// Claims a request for the desired history viewport, unless already loaded or pending.
    pub fn begin_scrollback_request(&mut self) -> Option<u64> {
        if self.in_copy_mode()
            || self.requested_scroll_offset == self.scroll_offset
            || self.pending_scrollback.is_some()
        {
            return None;
        }
        let generation = NEXT_SCROLLBACK_GENERATION.fetch_add(1, Ordering::Relaxed);
        self.pending_scrollback = Some(ScrollbackRequest::Offset(generation));
        Some(generation)
    }

    pub fn begin_anchored_scrollback(&mut self) -> u64 {
        let ticket = NEXT_SCROLLBACK_GENERATION.fetch_add(1, Ordering::Relaxed);
        self.requested_scroll_offset = self.scroll_offset;
        self.pending_scrollback = Some(ScrollbackRequest::Anchor(ticket));
        ticket
    }

    fn invalidate_offset_request(&mut self) {
        // An absolute row still identifies the same Find result within this generation.
        if matches!(self.pending_scrollback, Some(ScrollbackRequest::Offset(_))) {
            self.pending_scrollback = None;
        }
    }

    pub fn fail_scrollback(&mut self, generation: u64) -> bool {
        if !matches!(
            self.pending_scrollback,
            Some(ScrollbackRequest::Offset(ticket) | ScrollbackRequest::Anchor(ticket))
                if ticket == generation
        ) {
            return false;
        }
        self.pending_scrollback = None;
        self.requested_scroll_offset = self.scroll_offset;
        true
    }

    pub fn apply_scrollback(
        &mut self,
        generation: u64,
        total_scrollback: usize,
        rows: Vec<GridRow>,
        page: Option<HistoryPageBounds>,
    ) {
        if !matches!(
            self.pending_scrollback,
            Some(ScrollbackRequest::Offset(ticket)) if ticket == generation
        ) {
            return;
        }
        self.pending_scrollback = None;
        self.scrollback_len = total_scrollback;
        let offset = match page {
            Some(page) => page.offset_from_bottom,
            None => self
                .requested_scroll_offset
                .min(self.oldest_history_offset()),
        };
        self.show_anchored_history(total_scrollback, offset, rows, page);
    }

    pub fn show_anchored_history(
        &mut self,
        total_scrollback: usize,
        offset_from_bottom: usize,
        rows: Vec<GridRow>,
        page: Option<HistoryPageBounds>,
    ) {
        self.scrollback_len = total_scrollback;
        self.requested_scroll_offset = offset_from_bottom;
        self.scroll_offset = offset_from_bottom;
        self.live_view_start = 0;
        self.history_page = if offset_from_bottom == 0 { None } else { page };
        self.scrolled_rows = (offset_from_bottom != 0).then_some(rows);
        self.sync_image_clocks(Instant::now());
        self.mark_all_visible_dirty();
    }

    /// Local scrolling can hide an anchor while leaving part of its image visible.
    /// History pages already carry the daemon's clipping offset.
    pub(crate) fn rows_above_viewport(&self) -> &[GridRow] {
        if let Some(copy) = &self.copy {
            copy.rows_above_viewport()
        } else if self.scroll_offset == 0 {
            &self.viewport_rows[..self.live_view_start.min(self.viewport_rows.len())]
        } else {
            &[]
        }
    }

    /// Returns the rows currently visible in the pane viewport (scrolled history or live viewport).
    pub fn visible_rows(&self) -> &[GridRow] {
        if let Some(copy) = &self.copy {
            return copy.visible();
        }
        if self.scroll_offset > 0 {
            self.scrolled_rows.as_deref().unwrap_or_default()
        } else if self.live_view_start > 0 {
            let start = self.live_view_start.min(self.viewport_rows.len());
            let end = (start + self.rendered_live_rows()).min(self.viewport_rows.len());
            &self.viewport_rows[start..end]
        } else {
            &self.viewport_rows
        }
    }

    pub fn displayed_rows(&self) -> &[GridRow] {
        let rows = self.visible_rows();
        let count = if self.scroll_offset == 0 {
            self.rendered_live_rows()
        } else {
            self.history_page_rows()
        };
        &rows[..rows.len().min(count)]
    }

    pub fn set_scroll_offset(&mut self, offset: usize) {
        if self.requested_scroll_offset != offset {
            self.requested_scroll_offset = offset;
            self.pending_scrollback = None;
            if offset > 0 && self.live_view_start != 0 {
                self.live_view_start = 0;
                self.mark_all_visible_dirty();
            } else if offset == 0 {
                self.scroll_offset = 0;
                self.history_page = None;
                self.scrolled_rows = None;
                self.mark_all_visible_dirty();
            }
        }
    }

    /// Adjusts the requested offset by `delta` (positive = scroll up into history,
    /// negative = scroll down toward live output), clamped to the available history.
    pub fn adjust_scroll_offset(&mut self, delta: isize) -> usize {
        let origin = self.history_live_origin();
        let candidate = self
            .requested_scroll_offset
            .max(origin)
            .saturating_add_signed(delta);
        let clamped = if candidate > origin {
            candidate.min(
                self.history_page
                    .map_or_else(|| self.oldest_history_offset(), |page| page.oldest_offset),
            )
        } else {
            0
        };
        self.set_scroll_offset(clamped);
        self.requested_scroll_offset
    }

    pub fn history_page_target(&self, older: bool) -> Option<usize> {
        let page = self.history_page?;
        Some(if older {
            page.older_offset.min(page.oldest_offset)
        } else if page.newer_offset <= self.history_live_origin() {
            0
        } else {
            page.newer_offset
        })
    }

    pub fn has_history_page_bounds(&self) -> bool {
        self.history_page.is_some()
    }

    /// Restores the pane's normal live viewport.
    pub fn reset_scroll(&mut self) {
        self.set_live_view_start(0);
    }

    /// Newest row generation; pass it to `dirty_rows_since` to see later changes only.
    pub fn row_generation(&self) -> u64 {
        self.row_generation
    }

    /// Visible row indices that changed after `generation` and need `glyphon` re-shaping.
    pub fn dirty_rows_since(&self, generation: u64) -> Vec<usize> {
        self.row_generations
            .iter()
            .enumerate()
            .filter(|&(_, &row)| row > generation)
            .map(|(index, _)| index)
            .collect()
    }

    fn next_row_generation(&mut self) -> u64 {
        self.row_generation = NEXT_ROW_GENERATION.fetch_add(1, Ordering::Relaxed);
        self.row_generation
    }

    fn mark_row_dirty(&mut self, visible_index: usize) {
        let generation = self.next_row_generation();
        if self.row_generations.len() <= visible_index {
            self.row_generations.resize(visible_index + 1, 0);
        }
        self.row_generations[visible_index] = generation;
    }

    pub fn mark_all_visible_dirty(&mut self) {
        let len = self.visible_rows().len();
        let generation = self.next_row_generation();
        self.row_generations = vec![generation; len];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::{make_pane_summary, make_row, row_text};
    use daedalus_proto::{PaneRole, WorkspaceId};

    #[test]
    fn apply_delta_ignores_stale_or_duplicate_seq_after_snapshot() {
        let ws_id = WorkspaceId::new();
        let summary = make_pane_summary(ws_id, PaneRole::Agent);
        let mut pane = PaneViewState::from_summary(summary);

        // Initial delta when last_seq == 0 should still apply
        pane.apply_delta(GridDelta {
            terminal_modes: Default::default(),
            activity: None,
            insight: None,
            pane_id: pane.summary.id,
            seq: 1,
            cols: 10,
            rows: 2,
            cursor: CursorState::default(),
            history_generation: 0,
            scrollback_len: None,
            dirty_rows: vec![make_row(0, 0, "initial")],
        });
        assert_eq!(pane.last_seq, 1);
        assert_eq!(row_text(&pane.visible_rows()[0]), "initial");

        // Newer snapshot advances last_seq to 5
        pane.apply_snapshot(GridSnapshot {
            terminal_modes: Default::default(),
            activity: None,
            insight: None,
            pane_id: pane.summary.id,
            seq: 5,
            cols: 10,
            rows: 2,
            cursor: CursorState {
                col: 1,
                row: 0,
                visible: true,
            },
            rows_data: vec![make_row(0, 10, "fresh-row"), make_row(1, 11, "row-one")],
            history_generation: 0,
            scrollback_len: 0,
        });
        let drawn = pane.row_generation();

        // Older (seq < last_seq) and duplicate (seq == last_seq) deltas must be ignored
        for stale_seq in [4, 5] {
            pane.apply_delta(GridDelta {
                terminal_modes: Default::default(),
                activity: None,
                insight: None,
                pane_id: pane.summary.id,
                seq: stale_seq,
                cols: 10,
                rows: 2,
                cursor: CursorState {
                    col: 9,
                    row: 1,
                    visible: true,
                },
                history_generation: 0,
                scrollback_len: None,
                dirty_rows: vec![make_row(0, 10, "STALE")],
            });
            assert_eq!(pane.last_seq, 5);
            assert_eq!(row_text(&pane.visible_rows()[0]), "fresh-row");
            assert_eq!(pane.cursor.col, 1);
            assert!(pane.dirty_rows_since(drawn).is_empty());
        }

        // Newer delta (seq > last_seq) applies normally
        pane.apply_delta(GridDelta {
            terminal_modes: Default::default(),
            activity: None,
            insight: None,
            pane_id: pane.summary.id,
            seq: 6,
            cols: 10,
            rows: 2,
            cursor: CursorState {
                col: 4,
                row: 0,
                visible: true,
            },
            history_generation: 0,
            scrollback_len: None,
            dirty_rows: vec![make_row(0, 10, "newer-row")],
        });
        assert_eq!(pane.last_seq, 6);
        assert_eq!(row_text(&pane.visible_rows()[0]), "newer-row");
        assert_eq!(pane.cursor.col, 4);
        assert_eq!(pane.dirty_rows_since(drawn), vec![0]);
    }

    #[test]
    fn scrollback_offset_clamps_and_switches_visible_rows() {
        let ws_id = WorkspaceId::new();
        let summary = make_pane_summary(ws_id, PaneRole::Runner);
        let mut pane = PaneViewState::from_summary(summary);
        pane.apply_snapshot(GridSnapshot {
            terminal_modes: Default::default(),
            activity: None,
            insight: None,
            pane_id: pane.summary.id,
            seq: 1,
            cols: 20,
            rows: 2,
            cursor: CursorState::default(),
            rows_data: vec![make_row(0, 5, "live-0"), make_row(1, 6, "live-1")],
            history_generation: 0,
            scrollback_len: 5,
        });

        // Clamps above scrollback_len
        assert_eq!(pane.adjust_scroll_offset(100), 5);
        // Clamps below 0
        assert_eq!(pane.adjust_scroll_offset(-100), 0);

        // Scroll up 3 lines and load scrollback rows
        assert_eq!(pane.adjust_scroll_offset(3), 3);
        let generation = pane.begin_scrollback_request().unwrap();
        pane.apply_scrollback(
            generation,
            5,
            vec![make_row(0, 2, "hist-2"), make_row(1, 3, "hist-3")],
            None,
        );
        assert_eq!(row_text(&pane.visible_rows()[0]), "hist-2");
        assert_eq!(row_text(&pane.visible_rows()[1]), "hist-3");

        // Reset scroll returns to live viewport
        pane.reset_scroll();
        assert_eq!(pane.scroll_offset, 0);
        assert!(pane.scrolled_rows.is_none());
        assert_eq!(row_text(&pane.visible_rows()[0]), "live-0");
    }

    #[test]
    fn a_failed_scrollback_read_preserves_display_and_releases_its_retry() {
        let mut pane =
            PaneViewState::from_summary(make_pane_summary(WorkspaceId::new(), PaneRole::Agent));
        pane.set_scroll_offset(5);
        let first = pane.begin_scrollback_request().unwrap();
        pane.apply_scrollback(first, 20, vec![make_row(0, 15, "displayed")], None);
        pane.set_scroll_offset(6);
        let latest = pane.begin_scrollback_request().unwrap();

        assert!(!pane.fail_scrollback(first));
        assert!(pane.begin_scrollback_request().is_none());
        assert!(pane.fail_scrollback(latest));
        assert_eq!((pane.scroll_offset, pane.requested_scroll_offset), (5, 5));
        assert_eq!(row_text(&pane.visible_rows()[0]), "displayed");
        pane.set_scroll_offset(6);
        assert_ne!(pane.begin_scrollback_request().unwrap(), latest);
        assert_eq!(pane.requested_scroll_offset, 6);
    }

    #[test]
    fn stale_scrollback_cannot_replace_a_newer_offset_or_live_viewport() {
        let summary = make_pane_summary(WorkspaceId::new(), PaneRole::Runner);
        let mut pane = PaneViewState::from_summary(summary);
        pane.set_scroll_offset(5);
        let older = pane.begin_scrollback_request().unwrap();
        pane.set_scroll_offset(10);
        let newer = pane.begin_scrollback_request().unwrap();
        pane.apply_scrollback(older, 3, vec![make_row(0, 1, "stale")], None);
        assert_eq!(pane.requested_scroll_offset, 10);
        assert_eq!(pane.scroll_offset, 0);
        assert_eq!(pane.scrollback_len, 0);
        assert!(pane.visible_rows().is_empty());
        assert!(pane.begin_scrollback_request().is_none());
        pane.apply_scrollback(newer, 30, vec![make_row(0, 20, "current")], None);
        assert_eq!(row_text(&pane.visible_rows()[0]), "current");

        pane.set_scroll_offset(15);
        let pending = pane.begin_scrollback_request().unwrap();
        assert_eq!(pane.scroll_offset, 10);
        assert_eq!(row_text(&pane.visible_rows()[0]), "current");
        pane.reset_scroll();
        pane.apply_scrollback(pending, 40, vec![make_row(0, 25, "late")], None);
        assert_eq!(pane.scroll_offset, 0);
        assert_eq!(pane.scrollback_len, 30);
        assert!(pane.scrolled_rows.is_none());
    }

    #[test]
    fn resized_scrollback_requires_fresh_rows_even_at_the_same_offset() {
        let summary = make_pane_summary(WorkspaceId::new(), PaneRole::Runner);
        let mut pane = PaneViewState::from_summary(summary);
        pane.set_scroll_offset(5);
        let original = pane.begin_scrollback_request().unwrap();
        pane.apply_delta(GridDelta {
            terminal_modes: Default::default(),
            activity: None,
            insight: None,
            pane_id: pane.summary.id,
            seq: 1,
            cols: pane.summary.cols,
            rows: pane.summary.rows + 1,
            history_generation: 0,
            scrollback_len: None,
            dirty_rows: Vec::new(),
            cursor: CursorState::default(),
        });
        let resized = pane.begin_scrollback_request().unwrap();
        pane.apply_scrollback(original, 20, vec![make_row(0, 15, "wrong size")], None);
        assert!(pane.scrolled_rows.is_none());
        pane.apply_scrollback(resized, 20, vec![make_row(0, 15, "resized")], None);
        assert_eq!(row_text(&pane.visible_rows()[0]), "resized");
    }

    #[test]
    fn resizing_the_history_view_invalidates_its_navigation_bounds() {
        let summary = make_pane_summary(WorkspaceId::new(), PaneRole::Runner);
        let mut pane = PaneViewState::from_summary(summary);
        pane.set_scroll_offset(10);
        let generation = pane.begin_scrollback_request().unwrap();
        pane.apply_scrollback(
            generation,
            20,
            vec![make_row(0, 10, "displayed")],
            Some(HistoryPageBounds {
                offset_from_bottom: 10,
                oldest_offset: 20,
                older_offset: 11,
                newer_offset: 9,
            }),
        );
        assert_eq!(pane.history_page_target(true), Some(11));
        pane.set_rendered_rows(pane.summary.rows - 1);
        assert!(pane.history_page_target(true).is_none());
        assert!(pane.begin_scrollback_request().is_some());
    }
}
