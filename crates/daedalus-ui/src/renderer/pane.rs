use super::push_rect_border;
use super::quads::QuadInstance;
use super::{emit_cell_run_quad, push_chrome_badge, status_dot_color};
use crate::layout::{PaneRect, Rect};
use crate::state::{AppState, PaneViewState, SearchState};
use crate::theme::{Rgba, Theme};
use daedalus_proto::{CellFlags, Color, GridRow, PaneRole, PaneStatus};
use std::collections::HashMap;

pub(super) fn collect_pane_quads(
    quads: &mut Vec<QuadInstance>,
    pane_rect: &PaneRect,
    state: &AppState,
    theme: &Theme,
    scale_factor: f32,
    border_w: f32,
    frame: &mut super::inline_image::Frame<'_>,
) {
    let is_focused = pane_rect.role == state.focused_role;
    let pane_state = state.pane_at(pane_rect.role);
    collect_pane_chrome(
        quads,
        pane_rect,
        pane_state,
        theme,
        scale_factor,
        border_w,
        state.zoomed(),
    );
    if let Some(pane) = pane_state {
        let visible = pane.visible_rows();
        let grid = PaneGrid {
            rows: &visible[..visible.len().min(pane_rect.rows as usize)],
            pane_rect,
            theme,
            cell_size: frame.cell,
            border_w,
        };
        if (is_focused && state.image_preview_selected()) || state.agent_board_visible() {
            grid.backgrounds(quads);
        } else {
            frame.draw(quads, pane, grid.rows, pane_rect.viewport, |target| {
                grid.backgrounds(target)
            });
        }
        if let Some(search) = &state.search
            && search.pane_id == pane.summary.id
            && !search.matches.is_empty()
        {
            grid.search_highlights(quads, search);
        }
        grid.selection(quads, pane);
        grid.decorations(quads);
        grid.cursor(quads, pane, is_focused);
    }
    quads.push(
        QuadInstance::new(pane_rect.outer, theme.border_unfocused.with_alpha(0.82)).rounded(
            8.0 * scale_factor,
            border_w,
            0.0,
        ),
    );
    if is_focused && !state.zoomed() {
        let header = pane_rect.header;
        let inset = 7.0 * scale_factor;
        quads.push(
            QuadInstance::from_xywh(
                header.x + border_w,
                header.y + inset,
                2.0 * scale_factor,
                (header.height - 2.0 * inset).max(0.0),
                theme.border_focused,
            )
            .rounded(scale_factor, 0.0, 0.0),
        );
    }
}

fn collect_pane_chrome(
    quads: &mut Vec<QuadInstance>,
    pane_rect: &PaneRect,
    pane_state: Option<&PaneViewState>,
    theme: &Theme,
    scale_factor: f32,
    border_w: f32,
    zoomed: bool,
) {
    // Pane body & header backgrounds
    quads.push(QuadInstance::new(pane_rect.outer, theme.bg_pane).rounded(
        8.0 * scale_factor,
        0.0,
        0.0,
    ));
    quads.push(QuadInstance::new(pane_rect.header, theme.bg_header));
    if let Some(footer) = pane_rect.terminal_footer {
        quads.push(QuadInstance::from_xywh(
            footer.x,
            footer.y,
            footer.width,
            border_w,
            theme.border_unfocused.with_alpha(0.64),
        ));
    }

    // Terminal status stays separate from the focus indicator.
    let dot_color = pane_state.map_or_else(
        || theme.text_muted,
        |p| status_dot_color(p.summary.status, theme),
    );
    let dot_size = 7.0 * scale_factor;
    if !zoomed && !pane_rect.has_split_tabs {
        quads.push(
            QuadInstance::from_xywh(
                pane_rect.header.x + 9.0 * scale_factor,
                pane_rect.header.y + (pane_rect.header.height - dot_size) * 0.5,
                dot_size,
                dot_size,
                dot_color,
            )
            .rounded(dot_size * 0.5, 0.0, 0.0),
        );
    }

    // Action pill background + border
    if let Some(pill) = pane_rect.action_pill {
        let border = match pane_rect.process_role {
            PaneRole::Agent => theme.border_unfocused,
            PaneRole::Runner => theme.status_err.with_alpha(0.75),
            PaneRole::Service => theme.border_unfocused,
        };
        push_chrome_badge(quads, pill, theme, border_w, border);
    }

    // Header separator
    quads.push(QuadInstance::from_xywh(
        pane_rect.header.x,
        pane_rect.header.bottom() - border_w,
        pane_rect.header.width,
        border_w,
        theme.border_unfocused.with_alpha(0.64),
    ));
}

struct PaneGrid<'a> {
    rows: &'a [GridRow],
    pane_rect: &'a PaneRect,
    theme: &'a Theme,
    cell_size: (f32, f32),
    border_w: f32,
}

impl PaneGrid<'_> {
    fn backgrounds(&self, quads: &mut Vec<QuadInstance>) {
        let vp = self.pane_rect.viewport;
        let (cell_w, cell_h) = self.cell_size;
        // Run-length merged cell backgrounds
        for (row_idx, grid_row) in self.rows.iter().enumerate() {
            let row_y = vp.y + (row_idx as f32) * cell_h;
            let mut active_run: Option<(usize, usize, Rgba)> = None;

            for (col_idx, cell) in grid_row.cells.iter().enumerate() {
                if col_idx >= self.pane_rect.cols as usize {
                    break;
                }
                if cell.width == 0 {
                    continue;
                }
                let span = (cell.width as usize).min((self.pane_rect.cols as usize) - col_idx);
                let (_fg, bg_opt) = self.theme.resolve_cell_colors(cell.fg, cell.bg, cell.flags);

                match (active_run, bg_opt) {
                    (Some((start, end, prev_bg)), Some(bg)) if end == col_idx && prev_bg == bg => {
                        active_run = Some((start, col_idx + span, prev_bg));
                    }
                    (Some((start, end, prev_bg)), next_bg) => {
                        emit_cell_run_quad(quads, vp, row_y, start, end, cell_w, cell_h, prev_bg);
                        active_run = next_bg.map(|bg| (col_idx, col_idx + span, bg));
                    }
                    (None, Some(bg)) => {
                        active_run = Some((col_idx, col_idx + span, bg));
                    }
                    (None, None) => {}
                }
            }
            if let Some((start, end, bg)) = active_run {
                emit_cell_run_quad(quads, vp, row_y, start, end, cell_w, cell_h, bg);
            }
        }
    }

    fn search_highlights(&self, quads: &mut Vec<QuadInstance>, search: &SearchState) {
        let vp = self.pane_rect.viewport;
        let (cell_w, cell_h) = self.cell_size;
        // Index visible IDs but emit in visual row order, including repeated absolute IDs.
        let mut visible_matches: HashMap<_, Vec<_>> =
            self.rows.iter().map(|r| (r.abs_row, Vec::new())).collect();
        for (index, hit) in search.matches.iter().enumerate() {
            if let Some(matches) = visible_matches.get_mut(&hit.abs_row) {
                matches.push((index, hit.start_col, hit.end_col));
            }
            for span in &hit.continuations {
                if let Some(matches) = visible_matches.get_mut(&span.abs_row) {
                    matches.push((index, span.start_col, span.end_col));
                }
            }
        }
        for (row_idx, row) in self.rows.iter().enumerate() {
            let row_y = vp.y + (row_idx as f32) * cell_h;
            for &(match_idx, start, end) in &visible_matches[&row.abs_row] {
                let start_col = usize::from(start.min(self.pane_rect.cols));
                let end_col = usize::from(end.min(self.pane_rect.cols));
                if end_col <= start_col {
                    continue;
                }
                let is_active = match_idx == search.current_index;
                let uses_default_background =
                    row.cells.iter().take(end_col).skip(start_col).all(|cell| {
                        cell.bg == Color::Default && !cell.flags.contains(CellFlags::INVERSE)
                    });
                if uses_default_background {
                    let fill = self.theme.terminal_match_fill(is_active);
                    emit_cell_run_quad(quads, vp, row_y, start_col, end_col, cell_w, cell_h, fill);
                }
                let x = vp.x + (start_col as f32) * cell_w;
                let width =
                    (((end_col - start_col) as f32) * cell_w).min((vp.right() - x).max(0.0));
                if width <= 0.0 {
                    continue;
                }
                if is_active {
                    push_rect_border(
                        quads,
                        Rect::new(x, row_y, width, cell_h),
                        self.border_w,
                        self.theme.status_busy,
                    );
                } else {
                    quads.push(QuadInstance::from_xywh(
                        x,
                        row_y + cell_h - self.border_w,
                        width,
                        self.border_w,
                        self.theme.status_busy,
                    ));
                }
            }
        }
    }

    fn selection(&self, quads: &mut Vec<QuadInstance>, pane: &PaneViewState) {
        let vp = self.pane_rect.viewport;
        let (cell_w, cell_h) = self.cell_size;
        // Selection highlight quads
        if let Some(sel) = pane.selection {
            for (row_idx, _, columns) in crate::selection::displayed_selection(self.rows, &sel) {
                let end = columns.end.min(usize::from(self.pane_rect.cols));
                if columns.start < end {
                    let row_y = vp.y + (row_idx as f32) * cell_h;
                    emit_cell_run_quad(
                        quads,
                        vp,
                        row_y,
                        columns.start,
                        end,
                        cell_w,
                        cell_h,
                        self.theme.selection_bg,
                    );
                }
            }
        }
    }

    fn decorations(&self, quads: &mut Vec<QuadInstance>) {
        let vp = self.pane_rect.viewport;
        let (cell_w, cell_h) = self.cell_size;
        // Underline and strikethrough 1px bars
        let bar_h = self.border_w;
        for (row_idx, grid_row) in self.rows.iter().enumerate() {
            let row_y = vp.y + (row_idx as f32) * cell_h;
            for (col_idx, cell) in grid_row.cells.iter().enumerate() {
                if col_idx >= self.pane_rect.cols as usize {
                    break;
                }
                if cell.width == 0 {
                    continue;
                }
                let has_underline = cell.flags.contains(CellFlags::UNDERLINE);
                let has_strike = cell.flags.contains(CellFlags::STRIKETHROUGH);
                if !has_underline && !has_strike {
                    continue;
                }
                let (fg, _bg) = self.theme.resolve_cell_colors(cell.fg, cell.bg, cell.flags);
                let span = (cell.width as usize).min((self.pane_rect.cols as usize) - col_idx);
                let x = vp.x + (col_idx as f32) * cell_w;
                let w = ((span as f32) * cell_w).min((vp.right() - x).max(0.0));
                if w <= 0.0 {
                    continue;
                }
                if has_underline {
                    quads.push(QuadInstance::from_xywh(
                        x,
                        row_y + cell_h - bar_h,
                        w,
                        bar_h,
                        fg,
                    ));
                }
                if has_strike {
                    quads.push(QuadInstance::from_xywh(
                        x,
                        row_y + (cell_h * 0.5).floor(),
                        w,
                        bar_h,
                        fg,
                    ));
                }
            }
        }
    }

    fn cursor(&self, quads: &mut Vec<QuadInstance>, pane: &PaneViewState, is_focused: bool) {
        let vp = self.pane_rect.viewport;
        let (cell_w, cell_h) = self.cell_size;
        if pane.in_copy_mode() {
            if let Some(sel) = pane.selection
                && let Some(row) = self
                    .rows
                    .iter()
                    .position(|row| row.abs_row == sel.head.abs_row)
                && sel.head.col < self.pane_rect.cols
            {
                let x = vp.x + f32::from(sel.head.col) * cell_w;
                let y = vp.y + row as f32 * cell_h;
                push_rect_border(
                    quads,
                    Rect::new(x, y, cell_w, cell_h),
                    self.border_w,
                    self.theme.cursor_bg,
                );
            }
            return;
        }
        if pane.cursor.visible
            && !matches!(pane.summary.status, PaneStatus::Exited { .. })
            && pane.follows_live()
            && pane.cursor.col < self.pane_rect.cols
            && pane.cursor.row < self.pane_rect.rows
        {
            let cx = vp.x + (pane.cursor.col as f32) * cell_w;
            let cy = vp.y + (pane.cursor.row as f32) * cell_h;
            let cursor_rect = Rect::new(cx, cy, cell_w, cell_h);
            if is_focused {
                quads.push(QuadInstance::new(
                    cursor_rect,
                    self.theme.cursor_bg.with_alpha(0.65),
                ));
            } else {
                push_rect_border(
                    quads,
                    cursor_rect,
                    self.border_w,
                    self.theme.cursor_bg.with_alpha(0.80),
                );
            }
        }
    }
}
