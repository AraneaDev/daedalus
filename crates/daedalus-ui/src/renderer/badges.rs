use daedalus_proto::{AgentState, PaneStatus, StatusLevel};

use crate::layout::Rect;
use crate::layout::overlays::sanitize_scale;
use crate::presentation::agent_state_label;
use crate::theme::{Rgba, Theme};

/// Formats `(label, color)` for an [`AgentState`] badge.
pub fn agent_state_badge(state: AgentState, theme: &Theme) -> (&'static str, Rgba) {
    let color = match state {
        AgentState::WaitingForApproval => theme.status_busy,
        AgentState::Thinking => theme.border_focused,
        AgentState::Idle => theme.status_ok,
        AgentState::Error => theme.status_err,
    };
    (agent_state_label(state), color)
}

pub(super) fn sidebar_branch_badge_rect(row_rect: Rect, scale_factor: f32) -> Rect {
    let s = sanitize_scale(scale_factor);
    let left = row_rect.x + 49. * s;
    let width = (row_rect.right() - left - 6. * s).max(0.);
    Rect::new(left, row_rect.y + 24. * s, width, 16. * s)
}

pub(super) fn sidebar_docker_pill_rect(row_rect: Rect, scale_factor: f32) -> Rect {
    let s = sanitize_scale(scale_factor);
    let w = 64.0 * s;
    Rect::new(
        row_rect.right() - w - 6.0 * s,
        row_rect.y + 43. * s,
        w,
        15.0 * s,
    )
}

pub(super) fn external_status_color(level: StatusLevel, theme: &Theme) -> Rgba {
    match level {
        StatusLevel::Info => theme.border_focused,
        StatusLevel::Ok => theme.status_ok,
        StatusLevel::Warn => theme.status_busy,
        StatusLevel::Error => theme.status_err,
    }
}

pub(super) fn sidebar_external_badge_rect(
    row_rect: Rect,
    badge_idx: usize,
    badge_count: usize,
    scale_factor: f32,
) -> Rect {
    let s = sanitize_scale(scale_factor);
    let left_x = row_rect.x + 10.0 * s;
    let total_w = (row_rect.right() - 8.0 * s - left_x).max(0.0);
    let y = row_rect.y + 64.0 * s;
    let h = 16.0 * s;
    if badge_count <= 1 {
        Rect::new(left_x, y, total_w, h)
    } else {
        let gap = 4.0 * s;
        let w = ((total_w - gap) * 0.5).max(0.0);
        Rect::new(left_x + (badge_idx as f32) * (w + gap), y, w, h)
    }
}

pub(super) fn status_dot_color(status: PaneStatus, theme: &Theme) -> Rgba {
    match status {
        PaneStatus::Idle => theme.status_ok.scale_luminance(0.75),
        PaneStatus::Busy => theme.status_busy,
        PaneStatus::Starting => theme.border_focused,
        PaneStatus::Exited { .. } => theme.text_muted,
    }
}
