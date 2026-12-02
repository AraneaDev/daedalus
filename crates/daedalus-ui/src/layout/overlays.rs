use super::{BUTTON_HEIGHT, FIELD_HEIGHT, MODAL_HEADER_HEIGHT, PaneRect, Rect, button_in};
use crate::state::{CloseWorkspaceControl, CloseWorkspaceModalState};

pub use super::picker::{
    ChoicePickerLayout, action_palette_layout, choice_picker_layout, picker_item_rect,
    picker_modal_rect, picker_row_stride, preset_picker_layout,
};

const WORKTREE_MODAL_LOGICAL_WIDTH: f32 = 420.0;
const WORKTREE_MODAL_LOGICAL_HEIGHT: f32 = 298.;
const WORKTREE_PAD_LOGICAL: f32 = 17.;

const SEARCH_BAR_LOGICAL_WIDTH: f32 = 340.0;
const SEARCH_BAR_LOGICAL_HEIGHT: f32 = FIELD_HEIGHT + BUTTON_HEIGHT;

const CLOSE_MODAL_LOGICAL_WIDTH: f32 = 440.0;
const CLOSE_MODAL_LOGICAL_HEIGHT: f32 = 272.0;
const CLOSE_MODAL_PAD_LOGICAL: f32 = 16.0;
const CLOSE_MODAL_ROW_LOGICAL_HEIGHT: f32 = 26.0;
const CLOSE_MODAL_ROW_LOGICAL_GAP: f32 = 6.0;

pub(crate) fn sanitize_scale(scale_factor: f32) -> f32 {
    if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    }
}

/// Computes the centered physical-pixel rectangle of the "New Git Worktree" modal.
pub fn worktree_modal_rect(window_w: f32, window_h: f32, scale_factor: f32) -> Rect {
    let s = sanitize_scale(scale_factor);
    let margin_x = (12.0 * s).min(window_w.max(0.0) * 0.04);
    let margin_y = (12.0 * s).min(window_h.max(0.0) * 0.04);
    let modal_w = (WORKTREE_MODAL_LOGICAL_WIDTH * s).min((window_w - 2.0 * margin_x).max(0.0));
    let modal_h = (WORKTREE_MODAL_LOGICAL_HEIGHT * s).min((window_h - 2.0 * margin_y).max(0.0));
    let x = ((window_w - modal_w) * 0.5).max(0.0);
    let y = ((window_h - modal_h) * 0.5).max(0.0);
    Rect::new(x, y, modal_w, modal_h)
}

pub(crate) fn worktree_content_scale(modal: Rect, scale_factor: f32) -> f32 {
    sanitize_scale(scale_factor).min(modal.height / WORKTREE_MODAL_LOGICAL_HEIGHT)
}

pub fn worktree_button_rects(modal: Rect, scale_factor: f32) -> (Rect, Rect) {
    let s = worktree_content_scale(modal, scale_factor);
    let pad = (WORKTREE_PAD_LOGICAL * s).min(modal.width * 0.1);
    let gap = (8.0 * s).min(modal.width * 0.1);
    let width = ((modal.width - 2.0 * pad - gap) * 0.5)
        .max(0.)
        .min(144. * s);
    let height = super::BUTTON_HEIGHT * s;
    let y = modal.bottom() - 16.0 * s - height;
    (
        Rect::new(modal.right() - pad - 2.0 * width - gap, y, width, height),
        Rect::new(modal.right() - pad - width, y, width, height),
    )
}

/// Computes the physical-pixel rectangle of the branch input field inside the worktree modal.
pub fn worktree_input_rect(modal: Rect, scale_factor: f32) -> Rect {
    let s = worktree_content_scale(modal, scale_factor);
    let pad = (WORKTREE_PAD_LOGICAL * s).min(modal.width * 0.1);
    let x = modal.x + pad;
    let w = (modal.width - 2.0 * pad).max(0.0);
    let y = modal.y + (MODAL_HEADER_HEIGHT + 33.) * s;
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

pub(crate) fn worktree_discovery_panel(modal: Rect, scale: f32) -> Rect {
    let input = worktree_input_rect(modal, scale);
    let s = worktree_content_scale(modal, scale);
    Rect::new(input.x, input.bottom() + 58. * s, input.width, 72. * s)
}

pub fn worktree_discovery_rects(modal: Rect, scale: f32) -> [Rect; 3] {
    let panel = worktree_discovery_panel(modal, scale);
    let s = worktree_content_scale(modal, scale);
    let inset = (8. * s).min(panel.width * 0.1);
    let button = (29. * s).min(panel.width * 0.16);
    let y = panel.bottom() - (8. + BUTTON_HEIGHT) * s;
    [
        Rect::new(panel.x + inset, y, button, BUTTON_HEIGHT * s),
        Rect::new(
            panel.x + inset + button,
            y,
            (panel.width - 2. * (inset + button)).max(0.),
            BUTTON_HEIGHT * s,
        ),
        Rect::new(panel.right() - inset - button, y, button, BUTTON_HEIGHT * s),
    ]
}

/// Computes the top-right floating physical-pixel rectangle of the scrollback search bar
/// inside `pane_rect`.
pub fn search_bar_rect(pane_rect: &PaneRect, scale_factor: f32) -> Rect {
    let s = sanitize_scale(scale_factor);
    let margin = (8.0 * s).min(pane_rect.outer.width * 0.25);
    let bar_w = (SEARCH_BAR_LOGICAL_WIDTH * s).min(pane_rect.outer.width - 2.0 * margin);
    let body_h = (pane_rect.outer.bottom() - pane_rect.header.bottom()).max(0.0);
    let top_margin = (6.0 * s).min(body_h * 0.25);
    let bar_h = (SEARCH_BAR_LOGICAL_HEIGHT * s).min(body_h - top_margin);
    let x = pane_rect.outer.right() - bar_w - margin;
    let y = pane_rect.header.bottom() + top_margin;
    Rect::new(x, y, bar_w, bar_h)
}

fn search_query_height(bar: Rect) -> f32 {
    bar.height * FIELD_HEIGHT / SEARCH_BAR_LOGICAL_HEIGHT
}

pub fn search_query_rect(bar: Rect) -> Rect {
    let submit = search_submit_rect(bar);
    Rect::new(bar.x, bar.y, submit.x - bar.x, search_query_height(bar))
}

pub fn search_submit_rect(bar: Rect) -> Rect {
    let unit = bar.height / SEARCH_BAR_LOGICAL_HEIGHT;
    let width = (BUTTON_HEIGHT * unit).min(bar.width * 0.25);
    let slot = Rect::new(bar.right() - width, bar.y, width, search_query_height(bar));
    button_in(slot, unit)
}

/// Previous, next and match-case hit areas occupy the lower row of the search bar.
pub fn search_controls(bar: Rect) -> [Rect; 3] {
    let y = bar.y + search_query_height(bar);
    let h = bar.bottom() - y;
    let first = bar.width * 0.28;
    let second = bar.width * 0.22;
    [
        Rect::new(bar.x, y, first, h),
        Rect::new(bar.x + first, y, second, h),
        Rect::new(bar.x + first + second, y, bar.width - first - second, h),
    ]
}

pub(crate) fn search_case_box(case: Rect, scale: f32) -> Rect {
    let size = (12. * scale).min(case.height).min(case.width * 0.25);
    Rect::new(
        case.x + size,
        case.y + (case.height - size) / 2.,
        size,
        size,
    )
}

/// Computes the centered physical-pixel rectangle of the "Close Workspace" confirmation modal.
pub fn close_workspace_modal_rect(window_w: f32, window_h: f32, scale_factor: f32) -> Rect {
    let s = sanitize_scale(scale_factor);
    // Yield the outer margin first when the available space is tight.
    let modal_w =
        (CLOSE_MODAL_LOGICAL_WIDTH * s).min(window_w - (12.0 * s).min(window_w * 0.04) * 2.0);
    let modal_h =
        (CLOSE_MODAL_LOGICAL_HEIGHT * s).min(window_h - (12.0 * s).min(window_h * 0.025) * 2.0);
    let x = ((window_w - modal_w) * 0.5).max(0.0);
    let y = ((window_h - modal_h) * 0.5).max(0.0);
    Rect::new(x, y, modal_w, modal_h)
}

#[derive(Clone, Copy)]
pub(crate) struct CloseModalMetrics {
    pub(crate) scale: f32,
    pub(crate) compact: bool,
    pub(crate) header_height: f32,
    row_height: f32,
    row_gap: f32,
    pad: f32,
}

pub(crate) fn close_modal_metrics(modal: Rect, scale_factor: f32) -> CloseModalMetrics {
    let requested = sanitize_scale(scale_factor);
    let compact = modal.height < CLOSE_MODAL_LOGICAL_HEIGHT * requested - 0.01
        || modal.width < 310.0 * requested;
    let scale = requested.min(modal.height / 174.0).min(modal.width / 235.0);
    CloseModalMetrics {
        compact,
        scale,
        header_height: if compact { 25.0 } else { MODAL_HEADER_HEIGHT },
        row_height: if compact {
            22.0
        } else {
            CLOSE_MODAL_ROW_LOGICAL_HEIGHT
        },
        row_gap: if compact {
            1.0
        } else {
            CLOSE_MODAL_ROW_LOGICAL_GAP
        },
        pad: if compact {
            6.0
        } else {
            CLOSE_MODAL_PAD_LOGICAL
        },
    }
}

pub(crate) fn close_modal_dirty_banner_rect(modal: Rect, scale_factor: f32) -> Rect {
    let metrics = close_modal_metrics(modal, scale_factor);
    let s = metrics.scale;
    let pad = metrics.pad * s;
    Rect::new(
        modal.x + pad,
        modal.y + (if metrics.compact { 50.0 } else { 82.0 }) * s,
        (modal.width - 2.0 * pad).max(0.0),
        (if metrics.compact { 20.0 } else { 24.0 }) * s,
    )
}

fn close_modal_checkbox_start_y(
    modal: Rect,
    close_state: &CloseWorkspaceModalState,
    metrics: CloseModalMetrics,
) -> f32 {
    let s = metrics.scale;
    if metrics.compact {
        return modal.y + if close_state.is_dirty { 71.0 } else { 50.0 } * s;
    }
    if close_state.is_dirty {
        modal.y + 110.0 * s
    } else {
        modal.y + 82.0 * s
    }
}

fn close_modal_row_rect(modal: Rect, y: f32, metrics: CloseModalMetrics) -> Rect {
    let s = metrics.scale;
    let pad = metrics.pad * s;
    Rect::new(
        modal.x + pad,
        y,
        (modal.width - 2.0 * pad).max(0.0),
        metrics.row_height * s,
    )
}

pub(crate) fn modal_choice_box(row: Rect, scale: f32) -> Rect {
    let size = (16. * scale).min(row.height);
    Rect::new(row.x, row.y + (row.height - size) * 0.5, size, size)
}

/// Rectangle for the "Stop Docker Compose (c)" checkbox row inside the close modal.
pub fn close_modal_compose_rect(
    modal: Rect,
    close_state: &CloseWorkspaceModalState,
    scale_factor: f32,
) -> Rect {
    let metrics = close_modal_metrics(modal, scale_factor);
    let y = close_modal_checkbox_start_y(modal, close_state, metrics);
    close_modal_row_rect(modal, y, metrics)
}

/// Rectangle for the "Remove git worktree (w)" checkbox row inside the close modal (when `is_worktree`).
pub fn close_modal_worktree_rect(
    modal: Rect,
    close_state: &CloseWorkspaceModalState,
    scale_factor: f32,
) -> Option<Rect> {
    if !close_state.is_worktree {
        return None;
    }
    let metrics = close_modal_metrics(modal, scale_factor);
    let s = metrics.scale;
    let step = (metrics.row_height + metrics.row_gap) * s;
    let y = close_modal_checkbox_start_y(modal, close_state, metrics) + step;
    Some(close_modal_row_rect(modal, y, metrics))
}

/// Rectangle for the "Force remove dirty worktree (f)" checkbox row (when `is_worktree && is_dirty && remove_worktree`).
pub fn close_modal_force_rect(
    modal: Rect,
    close_state: &CloseWorkspaceModalState,
    scale_factor: f32,
) -> Option<Rect> {
    if !(close_state.is_worktree && close_state.is_dirty && close_state.remove_worktree) {
        return None;
    }
    let metrics = close_modal_metrics(modal, scale_factor);
    let s = metrics.scale;
    let step = (metrics.row_height + metrics.row_gap) * s;
    let y = close_modal_checkbox_start_y(modal, close_state, metrics) + 2.0 * step;
    Some(close_modal_row_rect(modal, y, metrics))
}

/// Rectangle for the Cancel button inside the close modal.
pub fn close_modal_cancel_rect(modal: Rect, scale_factor: f32) -> Rect {
    let metrics = close_modal_metrics(modal, scale_factor);
    let s = metrics.scale;
    let pad = metrics.pad * s;
    let gap = 10.0 * s;
    let btn_w = ((modal.width - 2.0 * pad - gap) * 0.5).max(0.0);
    let btn_h = BUTTON_HEIGHT * s;
    let y = modal.bottom() - btn_h - if metrics.compact { 4.0 } else { 28.0 } * s;
    Rect::new(modal.x + pad, y, btn_w, btn_h)
}

/// Rectangle for the Confirm button inside the close modal.
pub fn close_modal_confirm_rect(modal: Rect, scale_factor: f32) -> Rect {
    let metrics = close_modal_metrics(modal, scale_factor);
    let s = metrics.scale;
    let cancel = close_modal_cancel_rect(modal, scale_factor);
    let gap = 10.0 * s;
    let pad = metrics.pad * s;
    let btn_w = (modal.right() - pad - (cancel.right() + gap)).max(0.0);
    Rect::new(cancel.right() + gap, cancel.y, btn_w, cancel.height)
}

pub fn close_modal_control_rect(
    control: CloseWorkspaceControl,
    dialog: Rect,
    modal: &CloseWorkspaceModalState,
    scale: f32,
) -> Option<Rect> {
    match control {
        CloseWorkspaceControl::Compose => Some(close_modal_compose_rect(dialog, modal, scale)),
        CloseWorkspaceControl::Worktree => close_modal_worktree_rect(dialog, modal, scale),
        CloseWorkspaceControl::Force => close_modal_force_rect(dialog, modal, scale),
        CloseWorkspaceControl::Cancel => Some(close_modal_cancel_rect(dialog, scale)),
        CloseWorkspaceControl::Confirm => Some(close_modal_confirm_rect(dialog, scale)),
    }
}

/// Shared geometry for the approval panel and its accessible controls.
pub fn local_action_rects(width: f32, height: f32, scale: f32) -> (Rect, [Rect; 2]) {
    confirmation_rects(width, height, scale)
}

/// Shared geometry for compact confirmations, their painting and action targets.
pub fn confirmation_rects(width: f32, height: f32, scale: f32) -> (Rect, [Rect; 2]) {
    let modal = close_workspace_modal_rect(width, height, scale);
    (
        modal,
        [
            close_modal_cancel_rect(modal, scale),
            close_modal_confirm_rect(modal, scale),
        ],
    )
}
