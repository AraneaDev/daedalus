use super::{BUTTON_HEIGHT, FIELD_HEIGHT, MODAL_HEADER_HEIGHT, PaneRect, Rect, button_in};
use crate::state::{CloseWorkspaceControl, CloseWorkspaceModalState, SearchControl};

mod worktree;

pub use worktree::{
    WorktreeListLayout, worktree_branch_intents, worktree_button_rects, worktree_input_rect,
    worktree_modal_rect, worktree_target_rects,
};
pub(crate) use worktree::{worktree_content_scale, worktree_header, worktree_submission_status};

const SEARCH_BAR_LOGICAL_WIDTH: f32 = 340.0;
const SEARCH_BAR_LOGICAL_HEIGHT: f32 = FIELD_HEIGHT + BUTTON_HEIGHT;

const CLOSE_MODAL_LOGICAL_WIDTH: f32 = 440.0;
const CLOSE_MODAL_LOGICAL_HEIGHT: f32 = 292.0;
// Includes the dirty-worktree warning, three option rows, and the footer.
const CLOSE_MODAL_COMPACT_MIN_HEIGHT: f32 = 206.0;
const CLOSE_MODAL_PAD_LOGICAL: f32 = 16.0;
/// The least pitch of a team row once a short window squeezes them, in logical pixels.
const TEAM_ROW_MIN_PITCH: f32 = 14.0;
const CLOSE_MODAL_ROW_LOGICAL_HEIGHT: f32 = 26.0;
const CLOSE_MODAL_ROW_LOGICAL_GAP: f32 = 6.0;
/// The option rows the dialog's base height holds.
const CLOSE_MODAL_OPTION_ROWS: usize = 3;

pub(crate) fn sanitize_scale(scale_factor: f32) -> f32 {
    if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    }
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
    search_header_button(bar, search_close_rect(bar).x, 0.25)
}

pub fn search_close_rect(bar: Rect) -> Rect {
    search_header_button(bar, bar.right(), 0.38)
}

fn search_header_button(bar: Rect, right: f32, width_fraction: f32) -> Rect {
    let unit = bar.height / SEARCH_BAR_LOGICAL_HEIGHT;
    let width = (BUTTON_HEIGHT * unit).min(bar.width * width_fraction);
    let slot = Rect::new(right - width, bar.y, width, search_query_height(bar));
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

pub fn search_control_rect(bar: Rect, control: SearchControl) -> Rect {
    let [previous, next, case] = search_controls(bar);
    match control {
        SearchControl::Query => search_query_rect(bar),
        SearchControl::Submit => search_submit_rect(bar),
        SearchControl::Previous => previous,
        SearchControl::Next => next,
        SearchControl::MatchCase => case,
        SearchControl::Close => search_close_rect(bar),
    }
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
    centered_close_modal(window_w, window_h, scale_factor, CLOSE_MODAL_LOGICAL_HEIGHT)
}

/// The close dialog for `close_state`: taller by the team rows that do not fit beside its
/// options.
pub fn close_dialog_rect(
    window_w: f32,
    window_h: f32,
    scale_factor: f32,
    close_state: &CloseWorkspaceModalState,
) -> Rect {
    let rows = close_modal_option_rows(close_state) + close_state.team_rows();
    let extra = rows.saturating_sub(CLOSE_MODAL_OPTION_ROWS) as f32
        * (CLOSE_MODAL_ROW_LOGICAL_HEIGHT + CLOSE_MODAL_ROW_LOGICAL_GAP);
    centered_close_modal(
        window_w,
        window_h,
        scale_factor,
        CLOSE_MODAL_LOGICAL_HEIGHT + extra,
    )
}

fn centered_close_modal(window_w: f32, window_h: f32, scale_factor: f32, height: f32) -> Rect {
    let s = sanitize_scale(scale_factor);
    // Yield the outer margin first when the available space is tight.
    let modal_w =
        (CLOSE_MODAL_LOGICAL_WIDTH * s).min(window_w - (12.0 * s).min(window_w * 0.04) * 2.0);
    let modal_h = (height * s).min(window_h - (12.0 * s).min(window_h * 0.025) * 2.0);
    let x = ((window_w - modal_w) * 0.5).max(0.0);
    let y = ((window_h - modal_h) * 0.5).max(0.0);
    Rect::new(x, y, modal_w, modal_h)
}

/// The option rows the dialog keeps room for: Compose, and for a worktree its removal and,
/// when dirty, the forced removal. The team rows follow them.
fn close_modal_option_rows(close_state: &CloseWorkspaceModalState) -> usize {
    1 + usize::from(close_state.is_worktree)
        + usize::from(close_state.is_worktree && close_state.is_dirty)
}

/// The rows the team part of the dialog takes, in order, each with its text: the team note,
/// the clean-worktrees checkbox, then one line per kept worktree. The checkbox's entry has
/// `true`.
pub fn close_modal_team_rows(
    modal: Rect,
    close_state: &CloseWorkspaceModalState,
    scale_factor: f32,
) -> Vec<(Rect, String, bool)> {
    let metrics = close_modal_metrics(modal, scale_factor);
    let step = (metrics.row_height + metrics.row_gap) * metrics.scale;
    let start = close_modal_checkbox_start_y(modal, close_state, metrics)
        + close_modal_option_rows(close_state) as f32 * step;
    let texts = close_state
        .team_note()
        .map(|note| (note.to_string(), false))
        .into_iter()
        .chain(
            close_state
                .team_worktrees_label()
                .map(|label| (label, true)),
        )
        .chain(
            close_state
                .team_ignored_note()
                .map(|note| (note.to_string(), false)),
        )
        .chain(
            close_state
                .kept_team_worktrees()
                .into_iter()
                .map(|line| (line, false)),
        );
    let texts: Vec<(String, bool)> = texts.collect();
    // A short window has less room than the rows want: they tighten their pitch down to a
    // floor, and the rows past what fits give way to a line that counts them, rather than being
    // drawn over the buttons.
    let room = (close_modal_impact_rect(modal, scale_factor).y - start).max(0.);
    let floor = TEAM_ROW_MIN_PITCH * metrics.scale;
    let pitch = if texts.is_empty() {
        step
    } else {
        step.min((room / texts.len() as f32).max(floor))
    };
    let fits = if pitch > 0. {
        ((room / pitch).floor() as usize).max(1)
    } else {
        texts.len()
    };
    let shown = fit_team_rows(&texts, fits);
    shown
        .into_iter()
        .enumerate()
        .map(|(index, (text, checkbox))| {
            let mut rect = close_modal_row_rect(modal, start + index as f32 * pitch, metrics);
            rect.height = rect.height.min(pitch);
            (rect, text, checkbox)
        })
        .collect()
}

/// The rows of the dialog's team part that `fits` lines can hold. Rows that do not fit give
/// their last place to one line saying how many are left out. The checkbox is a control, so it
/// stays in view ahead of the cut: it takes the place of the last row shown, or, when only one
/// line fits, the hint's.
fn fit_team_rows(texts: &[(String, bool)], fits: usize) -> Vec<(String, bool)> {
    let total = texts.len();
    let mut shown: Vec<(String, bool)> = if total > fits {
        texts.iter().take(fits.saturating_sub(1)).cloned().collect()
    } else {
        texts.to_vec()
    };
    if let Some(checkbox) = texts.iter().find(|(_, checkbox)| *checkbox)
        && !shown.contains(checkbox)
    {
        match shown.last_mut() {
            Some(last) => *last = checkbox.clone(),
            None => shown.push(checkbox.clone()),
        }
    }
    let hidden = total - shown.len();
    if hidden > 0 && shown.len() < fits {
        shown.push((daedalus_proto::agent_team::close_rows_hidden(hidden), false));
    }
    shown
}

/// Rectangle for the "Remove {n} clean worktrees" checkbox, when there are clean team
/// worktrees.
pub fn close_modal_team_worktrees_rect(
    modal: Rect,
    close_state: &CloseWorkspaceModalState,
    scale_factor: f32,
) -> Option<Rect> {
    close_modal_team_rows(modal, close_state, scale_factor)
        .into_iter()
        .find(|(_, _, checkbox)| *checkbox)
        .map(|(rect, _, _)| rect)
}

#[derive(Clone, Copy)]
pub(crate) struct CloseModalMetrics {
    pub(crate) scale: f32,
    pub(crate) compact: bool,
    row_height: f32,
    row_gap: f32,
    pad: f32,
}

impl CloseModalMetrics {
    pub(crate) fn header(self, modal: Rect) -> Rect {
        Rect {
            height: MODAL_HEADER_HEIGHT * self.scale,
            ..modal
        }
    }
}

pub(crate) fn close_modal_metrics(modal: Rect, scale_factor: f32) -> CloseModalMetrics {
    let requested = sanitize_scale(scale_factor);
    let compact = modal.height < CLOSE_MODAL_LOGICAL_HEIGHT * requested - 0.01
        || modal.width < 310.0 * requested;
    let scale = requested
        .min(modal.height / CLOSE_MODAL_COMPACT_MIN_HEIGHT)
        .min(modal.width / 235.0);
    CloseModalMetrics {
        compact,
        scale,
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
        metrics.header(modal).bottom() + (if metrics.compact { 25.0 } else { 44.0 }) * s,
        (modal.width - 2.0 * pad).max(0.0),
        (if metrics.compact { 20.0 } else { 24.0 }) * s,
    )
}

pub(crate) fn close_modal_impact_rect(modal: Rect, scale_factor: f32) -> Rect {
    let metrics = close_modal_metrics(modal, scale_factor);
    let pad = metrics.pad * metrics.scale;
    let cancel = close_modal_cancel_rect(modal, scale_factor);
    Rect::new(
        modal.x + pad,
        cancel.y - 20. * metrics.scale,
        (modal.width - 2. * pad).max(0.),
        18. * metrics.scale,
    )
}

fn close_modal_checkbox_start_y(
    modal: Rect,
    close_state: &CloseWorkspaceModalState,
    metrics: CloseModalMetrics,
) -> f32 {
    let s = metrics.scale;
    if metrics.compact {
        return metrics.header(modal).bottom() + if close_state.is_dirty { 46.0 } else { 25.0 } * s;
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
        CloseWorkspaceControl::Previous | CloseWorkspaceControl::Next => {
            modal.group.as_ref()?;
            let mut rect = if control == CloseWorkspaceControl::Previous {
                close_modal_cancel_rect(dialog, scale)
            } else {
                close_modal_confirm_rect(dialog, scale)
            };
            rect.y -= rect.height + 6. * close_modal_metrics(dialog, scale).scale;
            Some(rect)
        }
        CloseWorkspaceControl::Cancel => Some(close_modal_cancel_rect(dialog, scale)),
        CloseWorkspaceControl::Confirm => Some(close_modal_confirm_rect(dialog, scale)),
        _ if modal.reviewing_group() => None,
        CloseWorkspaceControl::Compose => Some(close_modal_compose_rect(dialog, modal, scale)),
        CloseWorkspaceControl::Worktree => close_modal_worktree_rect(dialog, modal, scale),
        CloseWorkspaceControl::Force => close_modal_force_rect(dialog, modal, scale),
        CloseWorkspaceControl::TeamWorktrees => {
            close_modal_team_worktrees_rect(dialog, modal, scale)
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_confirmation_keeps_the_standard_header_and_fits_all_workspace_actions() {
        let mut state = CloseWorkspaceModalState::default();
        state.is_dirty = true;
        state.is_worktree = true;
        state.remove_worktree = true;

        for height in [640., 190.] {
            let (modal, [cancel, _]) = confirmation_rects(320., height, 1.);
            let metrics = close_modal_metrics(modal, 1.);
            assert!(metrics.compact);
            assert_eq!(
                metrics.header(modal).height,
                MODAL_HEADER_HEIGHT * metrics.scale
            );
            let warning = close_modal_dirty_banner_rect(modal, 1.);
            assert!(warning.y >= modal.y + (MODAL_HEADER_HEIGHT + 24.) * metrics.scale);
            let compose = close_modal_compose_rect(modal, &state, 1.);
            let worktree = close_modal_worktree_rect(modal, &state, 1.).unwrap();
            let force = close_modal_force_rect(modal, &state, 1.).unwrap();
            assert!(warning.bottom() <= compose.y);
            assert!(compose.bottom() <= worktree.y);
            assert!(worktree.bottom() <= force.y);
            let impact = close_modal_impact_rect(modal, 1.);
            assert!(force.bottom() <= impact.y);
            assert!(impact.bottom() <= cancel.y);
        }
    }

    #[test]
    fn team_rows_stay_above_the_impact_line_on_a_short_window() {
        use daedalus_proto::agent_team::WorktreeStatus;
        let kept = |n: usize| WorktreeStatus {
            registration_id: None,
            agent_pane: None,
            created_at_ms: 0,
            path: format!("/w/a{n}").into(),
            branch: format!("team/a{n}"),
            base_branch: "master".into(),
            agent: format!("agent-{n}"),
            agent_on_board: true,
            uncommitted: 2,
            changes: Vec::new(),
            ahead: 0,
            merged: true,
            error: None,
        };
        let mut state = CloseWorkspaceModalState::default();
        state.team_running = true;
        state.team_worktrees = (0..40).map(kept).collect();
        let modal = close_dialog_rect(1024., 600., 1., &state);
        let impact = close_modal_impact_rect(modal, 1.);
        let rows = close_modal_team_rows(modal, &state, 1.);
        assert!(!rows.is_empty());
        for (rect, ..) in &rows {
            assert!(rect.bottom() <= impact.y, "{rect:?} overlaps {impact:?}");
        }
        // Forty worktrees do not fit even tightened: the last line counts the rows left out.
        let (_, last, _) = rows.last().unwrap();
        let shown = rows.len() - 1;
        assert_eq!(
            *last,
            daedalus_proto::agent_team::close_rows_hidden(state.team_rows() - shown)
        );
        // The rows keep their order and never overlap one another.
        for pair in rows.windows(2) {
            assert!(pair[0].0.bottom() <= pair[1].0.y + 0.01);
        }
    }

    fn team_state(kept: usize, clean: usize) -> CloseWorkspaceModalState {
        use daedalus_proto::agent_team::WorktreeStatus;
        let status = |n: usize, uncommitted: u32| WorktreeStatus {
            registration_id: None,
            agent_pane: None,
            created_at_ms: 0,
            path: format!("/w/a{n}").into(),
            branch: format!("team/a{n}"),
            base_branch: "master".into(),
            agent: format!("agent-{n}"),
            agent_on_board: true,
            uncommitted,
            changes: Vec::new(),
            ahead: 0,
            merged: true,
            error: None,
        };
        let mut state = CloseWorkspaceModalState::default();
        state.team_running = true;
        state.team_worktrees = (0..kept)
            .map(|n| status(n, 2))
            .chain((kept..kept + clean).map(|n| status(n, 0)))
            .collect();
        state
    }

    #[test]
    fn a_short_window_says_how_many_team_rows_it_leaves_out() {
        let state = team_state(40, 0);
        for height in (120..=600).step_by(2) {
            let modal = close_dialog_rect(1024., height as f32, 1., &state);
            let rows = close_modal_team_rows(modal, &state, 1.);
            let shown = rows.len() - 1;
            assert_eq!(
                rows.last().unwrap().1,
                daedalus_proto::agent_team::close_rows_hidden(state.team_rows() - shown),
                "height {height}"
            );
        }
    }

    #[test]
    fn the_clean_worktrees_checkbox_stays_in_view_at_every_window_height() {
        let state = team_state(30, 3);
        for height in (120..=900).step_by(2) {
            let modal = close_dialog_rect(1024., height as f32, 1., &state);
            let rows = close_modal_team_rows(modal, &state, 1.);
            assert!(
                rows.iter().any(|(_, _, checkbox)| *checkbox),
                "no checkbox at {height}"
            );
        }
    }

    #[test]
    fn one_line_of_room_holds_the_hint_or_the_checkbox() {
        let row = |text: &str, checkbox| (text.to_string(), checkbox);
        let plain = [row("a", false), row("b", false), row("c", false)];
        assert_eq!(
            fit_team_rows(&plain, 1),
            [row(
                &daedalus_proto::agent_team::close_rows_hidden(3),
                false
            )]
        );
        let with_checkbox = [row("note", false), row("box", true), row("c", false)];
        assert_eq!(fit_team_rows(&with_checkbox, 1), [row("box", true)]);
        assert_eq!(
            fit_team_rows(&with_checkbox, 2),
            [
                row("box", true),
                row(&daedalus_proto::agent_team::close_rows_hidden(2), false)
            ]
        );
        assert_eq!(fit_team_rows(&with_checkbox, 3), with_checkbox);
    }
}
