use crate::state::inbox::InboxStatus;

use super::{
    badges::inbox_status_color, external_status_color, sidebar_branch_badge_rect,
    sidebar_docker_pill_rect, sidebar_external_badge_rect, status_dot_color,
};
use crate::layout::{
    Rect, SIDEBAR_ROW_LOGICAL_HEIGHT, sidebar_failed_run_rect, sidebar_workspace_close_rect,
};
use crate::presentation::{
    format_docker_health, format_external_source_tag, workspace_branch_badge, workspace_rail_status,
};
use crate::sidebar_content::{
    SidebarContent, SidebarRow, WORKSPACE_LOCATION_HEIGHT, WORKSPACE_PUBLISHER_BADGE_HEIGHT,
    WorkspaceLocation, workspace_card_height, workspace_publisher_statuses,
};
use crate::state::{AppState, WorkspaceView};
use crate::theme::{Rgba, Theme};
use std::sync::Arc;

pub(super) struct SidebarCards {
    pub list: Arc<SidebarContent>,
    pub indices: Vec<usize>,
    pub cards: Vec<Card>,
    pub recap: Vec<crate::recap::RecapEntry>,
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
                state.sidebar.scroll,
                scale,
            ))
        });
        let mut cards = Vec::new();
        let mut indices = Vec::new();
        for (row, rect) in list.rows[list.visible.clone()].iter().zip(&list.rects) {
            if let SidebarRow::Workspace(index) = row {
                let ws = &state.workspaces[*index];
                indices.push(*index);
                cards.push(Card::new(
                    ws,
                    *rect,
                    list.viewport.height,
                    list.locations.get(*index).and_then(Option::as_ref),
                    state,
                    scale,
                    theme,
                ));
            }
        }
        Self {
            list,
            indices,
            cards,
            recap: state
                .active_workspace()
                .map_or_else(Vec::new, |workspace| state.recap_rows(workspace)),
        }
    }
}

pub(super) struct SidebarSections {
    pub services_top: Option<f32>,
    pub recap_top: Option<f32>,
    pub divider: Option<f32>,
    pub recap_divider: Option<f32>,
}

impl SidebarSections {
    pub fn new(
        workspace: &WorkspaceView,
        sidebar: Rect,
        actions_bottom: f32,
        recap_entries: usize,
        scale: f32,
    ) -> Self {
        let line = super::text::CHROME_SUB_LINE_HEIGHT_LOGICAL * scale;
        let section_top = actions_bottom + 10. * scale;
        let available = sidebar.bottom() - section_top;
        let observations = workspace.containers.len() + workspace.bound_ports.len();
        let gap = 6. * scale;
        let show_services = if observations == 0 {
            available >= (2 + 1 + recap_entries.max(1)) as f32 * line + gap
        } else {
            available >= line
        };
        let services_height = (1 + observations.max(1)) as f32 * line;
        let recap_start = if show_services {
            section_top + services_height + gap
        } else {
            section_top
        };
        let show_recap = recap_start + 2. * line <= sidebar.bottom();
        Self {
            services_top: show_services.then_some(section_top),
            recap_top: show_recap.then_some(recap_start),
            divider: (show_services || show_recap).then_some(actions_bottom + 3. * scale),
            recap_divider: (show_services && show_recap).then_some(recap_start - 3. * scale),
        }
    }
}

pub(super) struct Card {
    pub rect: Rect,
    pub location: Option<(Rect, String)>,
    pub condensed_title: Option<String>,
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
    fn new(
        ws: &WorkspaceView,
        rect: Rect,
        viewport_height: f32,
        location: Option<&WorkspaceLocation>,
        state: &AppState,
        s: f32,
        theme: &Theme,
    ) -> Self {
        let activity = workspace_rail_status(state, ws);
        let dot = match activity.agent {
            Some(status) => inbox_status_color(status, theme),
            None => activity
                .terminal
                .map_or(theme.text_muted, |status| status_dot_color(status, theme)),
        };
        let location_top = if ws.external_statuses.is_empty() {
            workspace_card_height(ws) - 4.
        } else {
            workspace_card_height(ws)
        };
        let readable_height = rect.height.min(viewport_height);
        let show_location = readable_height >= (location_top + WORKSPACE_LOCATION_HEIGHT) * s;
        let title = state.rail_title(ws);
        let custom = state.format_label(&state.labels.workspace, ws, None, &title);
        let condensed_title = location
            .filter(|_| !show_location)
            .map(|location| {
                format!(
                    "{} · {}",
                    location.short_id,
                    custom.as_ref().unwrap_or(&title)
                )
            })
            .or_else(|| custom.clone());
        let location = location.filter(|_| show_location).map(|location| {
            let left = rect.x + 29. * s;
            let bounds = Rect::new(
                left,
                rect.y + location_top * s,
                (rect.right() - left - 6. * s).max(0.),
                WORKSPACE_LOCATION_HEIGHT * s,
            );
            (bounds, location.text.clone())
        });
        let left = rect.x + 29. * s;
        let mut card = Self {
            rect,
            location,
            condensed_title,
            dot,
            needs_reply: activity.agent.is_some_and(InboxStatus::waiting),
            full: readable_height >= SIDEBAR_ROW_LOGICAL_HEIGHT * s,
            title_width: (rect.right() - left - 32. * s).max(1.0),
            status: if custom.is_some() {
                String::new()
            } else {
                activity.label
            },
            status_width: (rect.width - 47. * s).max(1.0),
            badges: Vec::new(),
        };
        let runner_badge = if state.sidebar_runner_passed(ws) {
            Some((BadgeKind::Runner, "Passed", theme.status_ok))
        } else {
            state
                .sidebar_failed_runner(ws)
                .map(|_| (BadgeKind::FailedRun, "Failed", theme.status_err))
        };
        if let Some((kind, label, color)) = runner_badge {
            let bounds = sidebar_failed_run_rect(rect, s);
            card.title_width = (bounds.x - left - 4.0 * s).max(1.0);
            card.badges.push(Badge {
                kind,
                label: label.into(),
                color,
                bold: false,
                border: color.with_alpha(0.65),
                rect: bounds,
            });
        }
        if !card.full {
            return card;
        }
        if custom.is_none()
            && let Some((label, _)) = workspace_branch_badge(ws)
        {
            let mut rect = sidebar_branch_badge_rect(card.rect, s);
            let first_action = card.badges.first().map_or_else(
                || sidebar_workspace_close_rect(card.rect, s),
                |badge| badge.rect,
            );
            rect.width = rect.width.min((first_action.x - rect.x - 4. * s).max(0.));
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
            let rect = sidebar_docker_pill_rect(rect, &label, s);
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
        if readable_height < (SIDEBAR_ROW_LOGICAL_HEIGHT + WORKSPACE_PUBLISHER_BADGE_HEIGHT) * s {
            return card;
        }
        let statuses = workspace_publisher_statuses(ws);
        for (i, ext) in statuses.iter().enumerate() {
            let color = external_status_color(ext.level, theme);
            card.badges.push(Badge {
                kind: BadgeKind::External,
                label: format!(
                    "{} {}{}",
                    format_external_source_tag(&ext.source),
                    crate::sidebar_content::status_scope_prefix(ext),
                    ext.label
                ),
                color,
                bold: false,
                border: color.with_alpha(0.65),
                rect: sidebar_external_badge_rect(rect, i, statuses.len(), s),
            });
        }
        card
    }
}
