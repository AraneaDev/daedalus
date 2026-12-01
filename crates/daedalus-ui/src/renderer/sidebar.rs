use daedalus_proto::{AgentState, PaneRole, PaneStatus};

use super::{
    agent_state_badge, external_status_color, format_docker_health, format_external_source_tag,
    sidebar_branch_badge_rect, sidebar_docker_pill_rect, sidebar_external_badge_rect,
    status_dot_color, visible_external_statuses, workspace_branch_badge,
};
use crate::layout::{Rect, SIDEBAR_ROW_LOGICAL_HEIGHT, sidebar_failed_run_rect};
use crate::sidebar_content::{SidebarContent, SidebarRow};
use crate::state::{AppState, WorkspaceView};
use crate::theme::{Rgba, Theme};
use std::{collections::BTreeSet, sync::Arc};

pub(super) struct SidebarCards {
    pub list: Arc<SidebarContent>,
    pub indices: Vec<usize>,
    pub cards: Vec<Card>,
}

impl SidebarCards {
    pub fn new(
        state: &AppState,
        sidebar: Rect,
        scale: f32,
        theme: &Theme,
        prepared: Option<&Arc<SidebarContent>>,
    ) -> Self {
        let list = prepared.cloned().unwrap_or_else(|| {
            Arc::new(SidebarContent::for_workspaces(
                &state.workspaces,
                sidebar,
                state.sidebar_first,
                scale,
            ))
        });
        let mut cards = Vec::new();
        let mut indices = Vec::new();
        for (row, rect) in list.rows[list.visible.clone()].iter().zip(&list.rects) {
            if let SidebarRow::Workspace(index) = row {
                let ws = &state.workspaces[*index];
                indices.push(*index);
                cards.push(Card::new(ws, *rect, state, scale, theme));
            }
        }
        Self {
            list,
            indices,
            cards,
        }
    }
}

pub(super) struct Card {
    pub rect: Rect,
    pub dot: Rgba,
    pub needs_reply: bool,
    pub full: bool,
    pub title_width: f32,
    pub status: String,
    pub status_width: f32,
    pub badges: Vec<Badge>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum BadgeKind {
    FailedRun,
    Runner,
    Branch,
    Docker,
    External,
}

pub(super) struct Badge {
    pub kind: BadgeKind,
    pub rect: Rect,
    pub label: String,
    pub color: Rgba,
    pub border: Rgba,
    pub bold: bool,
}

impl Card {
    fn new(ws: &WorkspaceView, rect: Rect, state: &AppState, s: f32, theme: &Theme) -> Self {
        let agent = state.workspace_agent_state(ws);
        let panes = |role| state.workspace_panes(ws).rev().find(|p| p.role == role);
        let agent_status = panes(PaneRole::Agent).map(|p| p.status);
        let (label, dot) = match agent {
            Some(AgentState::WaitingForApproval) => ("Needs reply", theme.status_busy),
            Some(agent) => agent_state_badge(agent, theme),
            None => {
                let label = match agent_status {
                    Some(PaneStatus::Starting) => "Starting",
                    Some(PaneStatus::Idle) => "Idle",
                    Some(PaneStatus::Busy) => "Busy",
                    Some(PaneStatus::Exited { .. }) => "Exited",
                    None => "No Agent terminal",
                };
                let dot =
                    agent_status.map_or(theme.text_muted, |status| status_dot_color(status, theme));
                (label, dot)
            }
        };
        let ports = ws
            .bound_ports
            .iter()
            .map(|port| port.host_port)
            .collect::<BTreeSet<_>>()
            .len();
        let status = match ports {
            0 => label.to_owned(),
            1 => format!("{label} · 1 port"),
            n => format!("{label} · {n} ports"),
        };
        let left = rect.x + 29. * s;
        let mut card = Self {
            rect,
            dot,
            needs_reply: agent == Some(AgentState::WaitingForApproval),
            full: rect.height >= SIDEBAR_ROW_LOGICAL_HEIGHT * s,
            title_width: (rect.right() - left - 32. * s).max(1.0),
            status,
            status_width: (rect.width - 47. * s).max(1.0),
            badges: Vec::new(),
        };
        let runner_badge = if state.sidebar_runner_passed(ws) {
            Some((
                BadgeKind::Runner,
                "Passed",
                theme.status_ok,
                Rect::new(rect.right() - 80. * s, rect.y + 5. * s, 46. * s, 18. * s),
            ))
        } else {
            state.failed_runner(ws).map(|_| {
                (
                    BadgeKind::FailedRun,
                    "Failed →",
                    theme.bg_pane,
                    sidebar_failed_run_rect(rect, s),
                )
            })
        };
        if let Some((kind, label, color, bounds)) = runner_badge {
            card.title_width = (bounds.x - left - 4.0 * s).max(1.0);
            card.badges.push(Badge {
                kind,
                label: label.into(),
                color,
                bold: true,
                border: color.with_alpha(0.65),
                rect: bounds,
            });
        }
        if !card.full {
            return card;
        }
        if let Some((label, _)) = workspace_branch_badge(ws) {
            let rect = sidebar_branch_badge_rect(card.rect, s);
            let columns = (rect.width / (6.6 * s)) as usize;
            let label = super::text::truncate_left_with_ellipsis(&label, columns);
            card.badges.push(Badge {
                kind: BadgeKind::Branch,
                label,
                color: theme.branch_accent.unwrap_or(theme.text_muted),
                bold: false,
                border: theme.border_unfocused,
                rect,
            });
        }
        if let Some((label, healthy)) = format_docker_health(&ws.containers) {
            let color = if healthy {
                theme.status_ok
            } else {
                theme.status_err
            };
            let rect = sidebar_docker_pill_rect(rect, s);
            card.status_width = (rect.x - card.rect.x - 45. * s).max(1.);
            card.badges.push(Badge {
                kind: BadgeKind::Docker,
                label,
                color,
                bold: false,
                border: color.with_alpha(0.65),
                rect,
            });
        }
        if rect.height < crate::sidebar_content::workspace_card_height(ws) * s {
            return card;
        }
        let statuses = visible_external_statuses(ws);
        for (i, ext) in statuses.iter().enumerate() {
            let color = external_status_color(ext.level, theme);
            card.badges.push(Badge {
                kind: BadgeKind::External,
                label: format!("{} {}", format_external_source_tag(&ext.source), ext.label),
                color,
                bold: true,
                border: color.with_alpha(0.65),
                rect: sidebar_external_badge_rect(rect, i, statuses.len(), s),
            });
        }
        card
    }
}
