use super::sanitize_scale;
use crate::layout::{
    BUTTON_HEIGHT, FIELD_HEIGHT, MODAL_HEADER_HEIGHT, Rect, SCROLLBAR_GUTTER, modal_header_height,
    vertical_scrollbar,
};
use std::ops::Range;

const WORKTREE_MODAL_LOGICAL_WIDTH: f32 = 600.0;
const WORKTREE_BODY_LOGICAL_HEIGHT: f32 = 346.;
const WORKTREE_MODAL_LOGICAL_HEIGHT: f32 = MODAL_HEADER_HEIGHT + WORKTREE_BODY_LOGICAL_HEIGHT;
const WORKTREE_PAD_LOGICAL: f32 = 17.;

const MAX_VISIBLE_ROWS: usize = 4;
const ROW_STRIDE: f32 = BUTTON_HEIGHT + 4.;

/// Computes the centered physical-pixel rectangle of the "New Git Worktree" modal.
pub fn worktree_modal_rect(window_w: f32, window_h: f32, scale_factor: f32) -> Rect {
    worktree_modal_rect_for_checkouts(window_w, window_h, scale_factor, 0)
}

fn worktree_modal_rect_for_checkouts(
    window_w: f32,
    window_h: f32,
    scale_factor: f32,
    count: usize,
) -> Rect {
    let s = sanitize_scale(scale_factor);
    let margin_x = (12.0 * s).min(window_w.max(0.0) * 0.04);
    let margin_y = (12.0 * s).min(window_h.max(0.0) * 0.04);
    let modal_w = (WORKTREE_MODAL_LOGICAL_WIDTH * s).min((window_w - 2.0 * margin_x).max(0.0));
    let available = (window_h - 2.0 * margin_y).max(0.);
    let extra_rows = (((available / s - WORKTREE_MODAL_LOGICAL_HEIGHT) / ROW_STRIDE)
        .floor()
        .max(0.) as usize)
        .min(count.clamp(1, MAX_VISIBLE_ROWS) - 1);
    let modal_h =
        ((WORKTREE_MODAL_LOGICAL_HEIGHT + extra_rows as f32 * ROW_STRIDE) * s).min(available);
    let x = ((window_w - modal_w) * 0.5).max(0.0);
    let y = ((window_h - modal_h) * 0.5).max(0.0);
    Rect::new(x, y, modal_w, modal_h)
}

pub(crate) fn worktree_header(modal: Rect, scale_factor: f32) -> Rect {
    Rect {
        height: modal_header_height(modal, MODAL_HEADER_HEIGHT, sanitize_scale(scale_factor)),
        ..modal
    }
}

pub(crate) fn worktree_content_scale(modal: Rect, scale_factor: f32) -> f32 {
    let body_height = modal.height - worktree_header(modal, scale_factor).height;
    sanitize_scale(scale_factor).min(body_height / WORKTREE_BODY_LOGICAL_HEIGHT)
}

pub fn worktree_button_rects(modal: Rect, scale_factor: f32) -> (Rect, Rect) {
    let s = worktree_content_scale(modal, scale_factor);
    let pad = (WORKTREE_PAD_LOGICAL * s).min(modal.width * 0.1);
    let gap = (8.0 * s).min(modal.width * 0.1);
    let width = ((modal.width - 2.0 * pad - gap) * 0.5)
        .max(0.)
        .min(144. * s);
    let height = BUTTON_HEIGHT * s;
    let y = modal.bottom() - 16.0 * s - height;
    (
        Rect::new(modal.right() - pad - 2.0 * width - gap, y, width, height),
        Rect::new(modal.right() - pad - width, y, width, height),
    )
}

pub(crate) fn worktree_submission_status(modal: Rect, scale_factor: f32) -> Rect {
    let input = worktree_input_rect(modal, scale_factor);
    let s = worktree_content_scale(modal, scale_factor);
    let (cancel, _) = worktree_button_rects(modal, scale_factor);
    Rect::new(input.x, cancel.y - 19. * s, input.width, 17. * s)
}

/// Computes the physical-pixel rectangle of the branch input field inside the worktree modal.
pub fn worktree_input_rect(modal: Rect, scale_factor: f32) -> Rect {
    let s = worktree_content_scale(modal, scale_factor);
    let pad = (WORKTREE_PAD_LOGICAL * s).min(modal.width * 0.1);
    let x = modal.x + pad;
    let w = (modal.width - 2.0 * pad).max(0.0);
    let y = worktree_header(modal, scale_factor).bottom() + 33. * s;
    Rect::new(x, y, w, FIELD_HEIGHT * s)
}

pub fn worktree_branch_intents(modal: Rect, scale: f32) -> [Rect; 2] {
    let input = worktree_input_rect(modal, scale);
    let s = worktree_content_scale(modal, scale);
    let y = input.bottom() + 24. * s;
    let width = input.width / 2.;
    [
        Rect::new(input.x, y, width, BUTTON_HEIGHT * s),
        Rect::new(input.x + width, y, width, BUTTON_HEIGHT * s),
    ]
}

pub fn worktree_target_rects(modal: Rect, scale: f32) -> [Rect; 2] {
    let input = worktree_input_rect(modal, scale);
    let s = worktree_content_scale(modal, scale);
    let gap = (10. * s).min(input.width * 0.1);
    let width = (input.width - gap) * 0.4;
    let y = worktree_branch_intents(modal, scale)[0].bottom() + 26. * s;
    [
        Rect::new(input.x, y, width, input.height),
        Rect::new(
            input.x + width + gap,
            y,
            input.width - width - gap,
            input.height,
        ),
    ]
}

pub struct WorktreeListLayout {
    pub panel: Rect,
    pub viewport: Rect,
    pub visible: Range<usize>,
    pub capacity: usize,
    pub row_stride: f32,
    pub scrollbar: Option<(Rect, Rect)>,
    unit: f32,
}

impl WorktreeListLayout {
    pub fn for_view(
        width: f32,
        height: f32,
        scale: f32,
        count: usize,
        scroll: usize,
    ) -> (Rect, Self) {
        let modal = worktree_modal_rect_for_checkouts(width, height, scale, count);
        (modal, Self::new(modal, scale, count, scroll))
    }

    fn new(modal: Rect, scale: f32, count: usize, scroll: usize) -> Self {
        let input = worktree_input_rect(modal, scale);
        let unit = worktree_content_scale(modal, scale);
        let extra_rows = if unit > 0. {
            let body_height = modal.height - worktree_header(modal, scale).height;
            ((body_height / unit - WORKTREE_BODY_LOGICAL_HEIGHT) / ROW_STRIDE)
                .round()
                .max(0.) as usize
        } else {
            0
        };
        let capacity = 1 + extra_rows;
        let row_stride = ROW_STRIDE * unit;
        let panel = Rect::new(
            input.x,
            input.bottom() + 120. * unit,
            input.width,
            72. * unit + extra_rows as f32 * row_stride,
        );
        let inset = (8. * unit).min(panel.width * 0.1);
        let viewport = Rect::new(
            panel.x + inset,
            panel.y + 35. * unit,
            (panel.width - 2. * inset).max(0.),
            capacity as f32 * row_stride - 4. * unit,
        );
        let max_scroll = count.saturating_sub(capacity);
        let base = scroll.min(max_scroll);
        let scrollbar = (max_scroll > 0 && unit > 0.).then(|| {
            vertical_scrollbar(
                viewport,
                unit,
                count as f32 * row_stride,
                base as f32 / max_scroll as f32,
            )
        });
        Self {
            panel,
            viewport,
            visible: base..(base + capacity).min(count),
            capacity,
            row_stride,
            scrollbar,
            unit,
        }
    }

    pub fn row(&self, index: usize) -> Rect {
        let gutter = if self.scrollbar.is_some() {
            SCROLLBAR_GUTTER * self.unit
        } else {
            0.
        };
        Rect::new(
            self.viewport.x,
            self.viewport.y + index.saturating_sub(self.visible.start) as f32 * self.row_stride,
            (self.viewport.width - gutter).max(0.),
            BUTTON_HEIGHT * self.unit,
        )
    }
}
