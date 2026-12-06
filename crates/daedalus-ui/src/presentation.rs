//! Renderer-independent presentation of workspace and agent state: badge text and
//! the geometry the controller needs before a frame is drawn.

use daedalus_proto::{AgentState, ContainerHealth, PaneRole};

use crate::layout::overlays::sanitize_scale;
use crate::layout::{PaneRect, Rect};
use crate::state::WorkspaceView;

pub fn agent_state_label(state: AgentState) -> &'static str {
    match state {
        AgentState::WaitingForApproval => "Approval",
        AgentState::Thinking => "Thinking",
        AgentState::Idle => "Idle",
        AgentState::Error => "Error",
    }
}

/// Reserves space for Agent status text at the end of the tab strip.
pub fn pane_agent_status_rect(
    pane_rect: &PaneRect,
    label: &str,
    scale_factor: f32,
) -> Option<Rect> {
    if pane_rect.role != PaneRole::Agent {
        return None;
    }
    let s = sanitize_scale(scale_factor);
    let header = pane_rect.tab_strip(s);
    let right_edge = header.right() - 6.0 * s;
    let desired_w = ((label.chars().count() as f32) * 8.0 + 16.0) * s;
    let max_w = (right_edge - header.x - 24.0 * s).max(0.0);
    let label_w = desired_w.min(max_w);
    let row_height = header.height;
    let label_h = (row_height - 6.0 * s).clamp(0.0, 20.0 * s);
    if label_w >= 24.0 * s && label_h > 0.0 {
        Some(Rect::new(
            right_edge - label_w,
            header.y + (row_height - label_h) * 0.5,
            label_w,
            label_h,
        ))
    } else {
        None
    }
}

/// Formats a compact uppercase source tag for external tool badges (`[PHR]`, `[CAS]`, etc.).
pub fn format_external_source_tag(source: &str) -> String {
    let trimmed = source.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "phrourion" => "[PHR]".to_string(),
        "cassandra" => "[CAS]".to_string(),
        _ => {
            let short: String = trimmed
                .chars()
                .filter(|c| !c.is_whitespace())
                .take(3)
                .flat_map(|c| c.to_uppercase())
                .collect();
            if short.is_empty() {
                "[EXT]".to_string()
            } else {
                format!("[{short}]")
            }
        }
    }
}

pub(crate) fn active_external_detail_preview(ws: &WorkspaceView) -> Option<String> {
    let (source, detail) = crate::sidebar_content::workspace_publisher_detail(ws)?;
    Some(format!("{} {detail}", format_external_source_tag(source)))
}

pub(crate) fn workspace_branch_badge(ws: &WorkspaceView) -> Option<(String, bool)> {
    let is_wt = ws.slot_index > 0 || ws.git_status.is_some_and(|git| git.is_worktree);
    crate::sidebar_content::workspace_branch_label(ws).map(|label| (label, is_wt))
}

pub(crate) fn format_docker_health(containers: &[ContainerHealth]) -> Option<(String, bool)> {
    let (healthy, total) = crate::sidebar_content::docker_health_counts(containers)?;
    if healthy == total {
        Some((format!("{healthy}/{total} up"), true))
    } else {
        Some((format!("{healthy}/{total} up !"), false))
    }
}
