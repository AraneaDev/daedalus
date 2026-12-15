use daedalus_proto::{AgentState, PaneStatus, StatusLevel};

use crate::layout::Rect;
use crate::layout::overlays::sanitize_scale;
use crate::theme::{Rgba, Theme};

/// Formats `(label, color)` for an [`AgentState`] badge.
pub fn agent_state_badge(state: AgentState, theme: &Theme) -> (&'static str, Rgba) {
    let color = match state {
        AgentState::WaitingForApproval => theme.status_busy,
        AgentState::Thinking => theme.border_focused,
        AgentState::Idle => theme.status_ok,
        AgentState::Error => theme.status_err,
    };
    (state.header_label(), color)
}

pub(super) fn inbox_status_color(status: crate::state::inbox::InboxStatus, theme: &Theme) -> Rgba {
    use crate::state::inbox::InboxStatus;
    use daedalus_proto::ProgramState;
    match status {
        InboxStatus::Agent(state) => agent_state_badge(state, theme).1,
        InboxStatus::Report(report) => match report.state {
            ProgramState::Blocked => theme.status_busy,
            ProgramState::Working => theme.border_focused,
            ProgramState::Error => theme.status_err,
            ProgramState::Done | ProgramState::Idle => theme.status_ok,
        },
    }
}

pub(super) fn sidebar_branch_badge_rect(row_rect: Rect, scale_factor: f32) -> Rect {
    let s = sanitize_scale(scale_factor);
    let left = row_rect.x + 49. * s;
    let width = (row_rect.right() - left - 6. * s).max(0.);
    Rect::new(left, row_rect.y + 24. * s, width, 16. * s)
}

/// Right-aligned pill sized to `label` at the badge font (~7px a column plus the
/// 8px text inset), never narrower than the old fixed 64px.
pub(super) fn sidebar_docker_pill_rect(row_rect: Rect, label: &str, scale_factor: f32) -> Rect {
    let s = sanitize_scale(scale_factor);
    let w = (label.chars().count() as f32 * 7.0 + 8.0).max(64.0) * s;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_pill_grows_to_fit_its_label_and_stays_right_aligned() {
        let row = Rect::new(0., 0., 300., 60.);
        let short = sidebar_docker_pill_rect(row, "docker 2/2", 1.);
        let long = sidebar_docker_pill_rect(row, "docker 10/12 !", 1.);
        assert!(short.width >= 64.);
        assert!(long.width > short.width);
        // 8px of text inset plus ~7px a column at the badge font size.
        assert!(long.width >= 14. * 7. + 8.);
        assert!((short.right() - (row.right() - 6.)).abs() < 1e-3);
        assert!((long.right() - (row.right() - 6.)).abs() < 1e-3);
        let doubled = sidebar_docker_pill_rect(row, "docker 2/2", 2.);
        assert!((doubled.width - short.width * 2.).abs() < 1e-3);
    }
}
