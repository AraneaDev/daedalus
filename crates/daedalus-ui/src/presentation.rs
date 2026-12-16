//! Renderer-independent presentation of workspace and agent state: badge text and
//! the geometry the controller needs before a frame is drawn.

use std::collections::HashSet;

use crate::state::inbox::InboxStatus;
use daedalus_proto::{ContainerHealth, GitWorkspaceStatus, PaneRole, PaneStatus};

use crate::layout::overlays::sanitize_scale;
use crate::layout::{PaneRect, Rect};
use crate::sidebar_content::workspace_publisher_detail;
use crate::state::{AppState, WorkspaceView};

/// Reserves space for program or agent status text at the end of the tab strip.
pub fn pane_agent_status_rect(
    pane_rect: &PaneRect,
    label: &str,
    scale_factor: f32,
) -> Option<Rect> {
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
    let (status, detail) = workspace_publisher_detail(ws)?;
    Some(format!(
        "{} {}{detail}",
        format_external_source_tag(&status.source),
        crate::sidebar_content::status_scope_prefix(status)
    ))
}

pub(crate) fn workspace_branch_badge(ws: &WorkspaceView) -> Option<(String, bool)> {
    let is_wt = ws.slot_index > 0 || ws.git_status.is_some_and(|git| git.is_worktree);
    workspace_branch_label(ws).map(|label| (label, is_wt))
}

pub(crate) fn format_docker_health(containers: &[ContainerHealth]) -> Option<(String, bool)> {
    let (healthy, total) = docker_health_counts(containers)?;
    if healthy == total {
        Some((format!("docker {healthy}/{total}"), true))
    } else {
        // The `!` keeps "something is down" readable without the colour.
        Some((format!("docker {healthy}/{total} !"), false))
    }
}

pub fn docker_health_counts(containers: &[ContainerHealth]) -> Option<(usize, usize)> {
    let total = containers.len();
    if total == 0 {
        return None;
    }
    let up = containers
        .iter()
        .filter(|container| {
            container.state.eq_ignore_ascii_case("running")
                && container.health.as_deref() != Some("unhealthy")
        })
        .count();
    Some((up, total))
}

pub struct WorkspaceRailStatus {
    pub label: String,
    pub agent: Option<InboxStatus>,
    pub terminal: Option<PaneStatus>,
}

pub fn workspace_rail_status(state: &AppState, ws: &WorkspaceView) -> WorkspaceRailStatus {
    let agent = state.workspace_agent_state(ws);
    let terminal = state
        .workspace_panes(ws)
        .rfind(|pane| pane.role == PaneRole::Agent)
        .map(|p| p.status);
    let label = match agent {
        _ if ws.stopped => "Stopped",
        Some(InboxStatus::Agent(agent)) => agent.rail_label(),
        Some(report) => report.label(),
        None => match terminal {
            Some(status) => status.process_label().unwrap_or("Exited"),
            None => "No Agent terminal",
        },
    };
    let ports = ws
        .bound_ports
        .iter()
        .map(|port| port.host_port)
        .collect::<HashSet<_>>()
        .len();
    let label = match ports {
        0 => label.to_owned(),
        1 => format!("{label} · 1 port"),
        n => format!("{label} · {n} ports"),
    };
    WorkspaceRailStatus {
        label,
        agent,
        terminal,
    }
}

/// Formats compact git status indicators (`*`, `↑n`, `↓n`).
pub fn format_git_status_suffix(gs: &GitWorkspaceStatus) -> String {
    let mut parts = String::new();
    if gs.dirty {
        parts.push('*');
    }
    if gs.ahead > 0 {
        if !parts.is_empty() {
            parts.push(' ');
        }
        parts.push_str(&format!("↑{}", gs.ahead));
    }
    if gs.behind > 0 {
        if !parts.is_empty() {
            parts.push(' ');
        }
        parts.push_str(&format!("↓{}", gs.behind));
    }
    parts
}

pub fn workspace_branch_label(ws: &WorkspaceView) -> Option<String> {
    let mut label = match (&ws.git_branch, ws.slot_index > 0) {
        (Some(branch), true) => format!("wt{} · {branch}", ws.slot_index),
        (Some(branch), false) => branch.clone(),
        (None, true) => format!("wt{}", ws.slot_index),
        (None, false) => return None,
    };
    if let Some(ref git) = ws.git_status {
        let suffix = format_git_status_suffix(git);
        if !suffix.is_empty() {
            label.push(' ');
            label.push_str(&suffix);
        }
    }
    Some(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_status_suffix_lists_dirty_ahead_and_behind() {
        assert_eq!(
            format_git_status_suffix(&GitWorkspaceStatus {
                is_worktree: true,
                dirty: true,
                ahead: 2,
                behind: 1,
            }),
            "* ↑2 ↓1"
        );
        assert_eq!(
            format_git_status_suffix(&GitWorkspaceStatus {
                is_worktree: false,
                dirty: false,
                ahead: 3,
                behind: 0,
            }),
            "↑3"
        );
        assert_eq!(format_git_status_suffix(&GitWorkspaceStatus::default()), "");
    }

    fn container(state: &str, health: Option<&str>) -> ContainerHealth {
        ContainerHealth {
            name: "app".into(),
            service: None,
            state: state.into(),
            health: health.map(Into::into),
            ports: Vec::new(),
        }
    }

    #[test]
    fn docker_health_label_names_docker_and_flags_containers_that_are_down() {
        assert_eq!(format_docker_health(&[]), None);
        assert_eq!(
            format_docker_health(&[
                container("running", None),
                container("running", Some("healthy"))
            ]),
            Some(("docker 2/2".to_string(), true))
        );
        assert_eq!(
            format_docker_health(&[
                container("exited", None),
                container("running", Some("healthy"))
            ]),
            Some(("docker 1/2 !".to_string(), false))
        );
        assert_eq!(
            format_docker_health(&[container("running", Some("unhealthy"))]),
            Some(("docker 0/1 !".to_string(), false))
        );
    }
}
