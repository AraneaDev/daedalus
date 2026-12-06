use super::{
    AppState, CHROME_FONT_SIZE_LOGICAL, CHROME_LINE_HEIGHT_LOGICAL, CHROME_SUB_FONT_SIZE_LOGICAL,
    CHROME_SUB_LINE_HEIGHT_LOGICAL, ChromeLineSpec, Rect, TextLayer, TextRenderer, Theme,
    WorkspaceLayout,
};
use crate::layout::overlays::{
    search_case_box, search_close_rect, search_controls, search_query_rect, search_submit_rect,
};
use crate::renderer::workbench_icons::WorkbenchIcon;
use crate::state::{SearchControl, SearchState};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

pub(super) struct FindQueryHit {
    item: usize,
    field: Rect,
    generation: u64,
    cursor: usize,
    prefix_len: usize,
    source: Range<usize>,
}

impl TextRenderer {
    pub(super) fn build_search_bar_items(
        &mut self,
        search: &SearchState,
        state: &AppState,
        layout: &WorkspaceLayout,
        theme: &Theme,
    ) {
        let s = self.scale_factor;
        let Some(bar) = layout.terminal_search_bar(state, s) else {
            return;
        };
        let [prev, next, case] = search_controls(bar);
        let compact = bar.width < 260.0 * s;
        let case_label = if compact { "Aa" } else { "Match case (F4)" };
        let has_matches = !search.matches.is_empty();
        for (rect, icon) in [
            (prev, WorkbenchIcon::ChevronUp),
            (next, WorkbenchIcon::ChevronDown),
        ] {
            if rect == next && search.error.is_some() {
                continue;
            }
            let color = if has_matches {
                theme.text_primary
            } else {
                theme.text_muted
            };
            self.modal_icon(icon, rect, 14.0 * s, color);
        }
        let submit_color = if search.query.is_empty() {
            theme.text_muted
        } else {
            theme.text_primary
        };
        self.modal_icon(
            WorkbenchIcon::Search,
            search_submit_rect(bar),
            14. * s,
            submit_color,
        );
        self.modal_icon(
            WorkbenchIcon::Close,
            search_close_rect(bar),
            14. * s,
            theme.text_primary,
        );
        if search.error.is_some() {
            self.modal_icon_button("Retry", next, WorkbenchIcon::Refresh, s, theme.text_primary);
        }
        let case_box = search_case_box(case, s);
        if search.case_sensitive {
            self.modal_icon(WorkbenchIcon::Check, case_box, 10. * s, theme.bg_pane);
        }
        let case_left = case_box.right() + 6. * s;
        self.push_modal_line(ChromeLineSpec {
            text: case_label,
            left: case_left,
            top: case.y + (case.height - CHROME_SUB_LINE_HEIGHT_LOGICAL * s) * 0.5,
            max_w: (case.right() - case_left).max(0.),
            bounds: case,
            font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL,
            line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL,
            color: theme.text_primary,
            bold: false,
        });
        let bar = search_query_rect(bar);
        let columns = layout.terminal_search_pane(state).map(|pane| pane.cols);
        let counter = search.status_label(columns).unwrap_or_default();
        let pad = (8.0 * s).min(bar.width * 0.25);
        let content_width = bar.width - 2.0 * pad;
        let counter_w = (counter.chars().count() as f32 * CHROME_SUB_FONT_SIZE_LOGICAL * s * 0.65)
            .min(content_width * 0.45);
        let gap = if counter.is_empty() { 0.0 } else { pad };
        let query_max_w = (content_width - counter_w - gap).max(0.0);
        let approx_char_w = (CHROME_FONT_SIZE_LOGICAL * s * 0.62).max(1.0);
        let (prefix, query_color) = if bar.width >= 260. * s {
            ("Search: ", theme.text_primary)
        } else if search.query.is_empty() {
            ("Find ", theme.text_muted)
        } else {
            ("", theme.text_primary)
        };
        let capacity = ((query_max_w / approx_char_w).ceil() as usize).max(3) * 2;
        let cursor = search.cursor();
        // Shape only the text around the caret, with room for proportional glyph widths.
        let start = search.query[..cursor]
            .grapheme_indices(true)
            .rev()
            .nth(capacity)
            .map_or(0, |(start, _)| start);
        let end = search.query[cursor..]
            .grapheme_indices(true)
            .nth(capacity)
            .map_or(search.query.len(), |(end, _)| cursor + end);
        let query_line = format!("{prefix}{}", &search.query[start..end]);
        let selection = search.selection();
        let anchor = if selection.start == cursor {
            selection.end
        } else {
            selection.start
        };
        let local = |index: usize| prefix.len() + index.clamp(start, end) - start;

        let query_bounds = Rect::new(bar.x + pad, bar.y, query_max_w, bar.height);
        let item = self.modal_items.len();
        self.push_editable_line(
            ChromeLineSpec {
                text: &query_line,
                left: bar.x + pad,
                top: bar.y + (bar.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
                max_w: query_max_w,
                bounds: query_bounds,
                font_size_logical: CHROME_FONT_SIZE_LOGICAL,
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
                color: query_color,
                bold: false,
            },
            &query_line,
            local(anchor)..local(cursor),
            0..query_line.len(),
            theme,
            TextLayer::Modal {
                caret_visible: search.focused_control() == SearchControl::Query,
            },
        );
        if self.modal_items.len() > item {
            self.find_query_hit = Some(FindQueryHit {
                item,
                field: bar,
                generation: search.generation,
                cursor,
                prefix_len: prefix.len(),
                source: start..end,
            });
        }

        if counter.is_empty() {
            return;
        }
        let counter_left = bar.right() - pad - counter_w;
        let counter_bounds = Rect::new(counter_left, bar.y, counter_w, bar.height);
        self.push_modal_line(ChromeLineSpec {
            text: &counter,
            left: counter_left,
            top: bar.y + (bar.height - CHROME_SUB_LINE_HEIGHT_LOGICAL * s) * 0.5,
            max_w: counter_bounds.width,
            bounds: counter_bounds,
            font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL,
            line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL,
            color: theme.text_muted,
            bold: false,
        });
    }

    pub(in crate::renderer) fn find_query_index_at(
        &self,
        field: Rect,
        search: &SearchState,
        x: f32,
    ) -> Option<usize> {
        let hit = self.find_query_hit.as_ref().filter(|hit| {
            hit.field == field
                && hit.generation == search.generation
                && hit.cursor == search.cursor()
        })?;
        let item = &self.modal_items[hit.item];
        let x = x.clamp(item.bounds.left as f32, item.bounds.right as f32) - item.left;
        let cursor = item
            .buffer
            .hit(x, item.buffer.metrics().line_height * 0.5)?;
        Some(
            hit.source.start
                + cursor
                    .index
                    .saturating_sub(hit.prefix_len)
                    .min(hit.source.len()),
        )
    }
}
