use super::super::{
    AppState, CHROME_BADGE_FONT_SIZE_LOGICAL, CHROME_BADGE_LINE_HEIGHT_LOGICAL,
    CHROME_BTN_FONT_SIZE_LOGICAL, CHROME_FONT_SIZE_LOGICAL, CHROME_LINE_HEIGHT_LOGICAL,
    CHROME_SUB_FONT_SIZE_LOGICAL, CHROME_SUB_LINE_HEIGHT_LOGICAL, ChromeLineSpec, ChromeText, Rect,
    TextRenderer, Theme, WorkspaceLayout, label_with_trailing_detail, rect_to_bounds,
    truncate_right_with_ellipsis,
};
use super::recap_heading;
use crate::layout::sidebar_workspace_close_rect;
use crate::presentation::active_external_detail_preview;
use crate::renderer::sidebar::{Badge, BadgeKind, Card, SidebarSections};
use crate::renderer::workbench_icons::WorkbenchIcon;
use crate::renderer::{SidebarCards, external_status_color};
use crate::state::WorkspaceView;

fn workspace_disclosure_labels(
    expanded: bool,
    workspace: Option<&str>,
    branch: Option<&str>,
    remote_host: Option<&str>,
) -> [Option<String>; 6] {
    let arrow = if expanded { "▾" } else { "▸" };
    let current = workspace.filter(|_| !expanded);
    let title = if let Some(name) = current {
        format!("{arrow} Workspaces · {name}")
    } else {
        format!("{arrow} Workspaces")
    };
    [
        remote_host.map(|host| format!("{title}  [REMOTE: {host}]")),
        current
            .zip(branch)
            .map(|(name, branch)| format!("{arrow} {name} · {branch}")),
        Some(title),
        current.map(|name| format!("{arrow} {name}")),
        Some(format!("{arrow} List")),
        Some(arrow.to_owned()),
    ]
}

fn widget_status_label(level: daedalus_proto::StatusLevel, text: &str) -> String {
    format!("{} · {text}", level.label())
}

fn service_observations(ws: &WorkspaceView, columns: usize) -> Vec<String> {
    let mut lines: Vec<_> = ws
        .containers
        .iter()
        .map(|container| {
            let name = container.service.as_ref().unwrap_or(&container.name);
            let status = container.health.as_ref().unwrap_or(&container.state);
            label_with_trailing_detail(name, status, columns)
        })
        .collect();
    for port in &ws.bound_ports {
        let label = port.service.as_deref().unwrap_or("Port");
        lines.push(label_with_trailing_detail(
            label,
            &format!("bound :{}", port.host_port),
            columns,
        ));
    }
    if lines.is_empty() {
        lines.push("No service observations".into());
    }
    lines
}

fn sidebar_badge_line(badge: &Badge, s: f32) -> ChromeLineSpec<'_> {
    let compact = matches!(
        badge.kind,
        BadgeKind::Runner | BadgeKind::FailedRun | BadgeKind::External
    );
    let top_inset = match badge.kind {
        BadgeKind::Runner | BadgeKind::FailedRun | BadgeKind::External => {
            (badge.rect.height / s - CHROME_SUB_LINE_HEIGHT_LOGICAL) * 0.5
        }
        BadgeKind::Branch => 0.0,
        BadgeKind::Docker => 0.0,
    };
    let rect = badge.rect;
    ChromeLineSpec {
        text: &badge.label,
        bounds: rect,
        left: rect.x + if compact { 4.0 } else { 5.0 } * s,
        top: rect.y + top_inset * s,
        max_w: (rect.width - if compact { 4.0 } else { 8.0 } * s).max(1.0),
        font_size_logical: match badge.kind {
            BadgeKind::Runner | BadgeKind::FailedRun | BadgeKind::External => 11.,
            _ => CHROME_BADGE_FONT_SIZE_LOGICAL,
        },
        line_height_logical: if compact {
            CHROME_SUB_LINE_HEIGHT_LOGICAL
        } else {
            CHROME_BADGE_LINE_HEIGHT_LOGICAL
        },
        color: badge.color,
        bold: badge.bold,
    }
}

impl TextRenderer {
    pub(super) fn build_sidebar_toggle_text(
        &mut self,
        state: &AppState,
        layout: &WorkspaceLayout,
        theme: &Theme,
        cards: Option<&SidebarCards>,
    ) {
        let s = self.scale_factor;

        let arrows = cards.and_then(|cards| cards.list.arrows);
        if let (Some(header), Some(toggle)) =
            (layout.sidebar_toggle, layout.workspace_disclosure(s))
        {
            if layout.workspace_toolbar(s).is_none() {
                let button = crate::layout::settings_button(header, arrows, s);
                self.sidebar_glyph(
                    WorkbenchIcon::Settings,
                    button,
                    button.x + (button.width - 14. * s) / 2.,
                    theme.text_primary,
                );
            }
            if state.active_workspace_id.is_some() {
                let primary = layout.run_tests_button.or(layout.launch_button);
                for (target, label) in [
                    (layout.launch_button, "Launch"),
                    (layout.run_tests_button, "Run tests"),
                    (
                        layout.layout_button,
                        if state.zoomed() { "Split" } else { "Focus" },
                    ),
                ] {
                    let Some(target) = target else { continue };
                    if layout.launch_button == Some(target) {
                        self.sidebar_action(
                            target,
                            WorkbenchIcon::Launch,
                            "Launch",
                            theme.border_focused,
                        );
                        continue;
                    }
                    self.push_chrome_button(ChromeLineSpec {
                        text: label,
                        bounds: target,
                        left: target.x + 3. * s,
                        top: target.y + (target.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
                        max_w: target.width - 6. * s,
                        font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL,
                        line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
                        color: if primary == Some(target) {
                            theme.border_focused
                        } else {
                            theme.text_primary
                        },
                        bold: false,
                    });
                }
            }
            if layout.workspace_toolbar(s).is_some() {
                let x = toggle.x + 7. * s;
                let icon = if layout.sidebar.is_some() {
                    WorkbenchIcon::ChevronDown
                } else {
                    WorkbenchIcon::ChevronRight
                };
                self.sidebar_glyph(icon, toggle, x, theme.text_muted);
                if toggle.width >= 104. * s {
                    self.push_chrome_line(ChromeLineSpec {
                        text: "Workspaces",
                        left: x + 18. * s,
                        top: toggle.y + (toggle.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
                        max_w: toggle.width - 25. * s,
                        bounds: toggle,
                        font_size_logical: 13.,
                        line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
                        color: theme.text_primary,
                        bold: false,
                    });
                }
                return;
            }
            let inset = (toggle.width * 0.12).clamp(3.0 * s, 10.0 * s);
            let max_w = (toggle.width - 2.0 * inset).max(1.0);
            let workspace = state
                .active_workspace()
                .filter(|_| layout.workspace_header.is_none());
            let labels = if layout.workspace_header.is_some() && layout.sidebar.is_some() {
                [
                    Some("Workspaces".into()),
                    Some("List".into()),
                    None,
                    None,
                    None,
                    None,
                ]
            } else {
                workspace_disclosure_labels(
                    layout.sidebar.is_some(),
                    workspace.map(|ws| ws.name.as_str()),
                    workspace.and_then(|ws| ws.git_branch.as_deref()),
                    state.remote_host.as_deref(),
                )
            };
            for label in labels.into_iter().flatten() {
                // Shape candidates before choosing one. The chrome uses a
                // proportional font, while terminal cell widths are monospace.
                let unwrapped = label.len() as f32 * CHROME_FONT_SIZE_LOGICAL * s * 2.0;
                let spec = ChromeLineSpec {
                    text: &label,
                    left: toggle.x + inset,
                    top: toggle.y + (toggle.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
                    max_w: unwrapped,
                    bounds: toggle,
                    font_size_logical: CHROME_FONT_SIZE_LOGICAL,
                    line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
                    color: theme.text_primary,
                    bold: layout.workspace_toolbar(s).is_none(),
                };
                if let Some(item) = self.build_chrome_text(spec, ChromeText::START)
                    && item.buffer.layout_runs().all(|run| run.line_w <= max_w)
                {
                    self.chrome_items.push(item);
                    break;
                }
            }
        }
    }

    pub(super) fn build_sidebar_text(
        &mut self,
        state: &AppState,
        layout: &WorkspaceLayout,
        theme: &Theme,
        cards: Option<&SidebarCards>,
    ) {
        let s = self.scale_factor;
        let arrows = cards.and_then(|cards| cards.list.arrows);

        if let (Some(sidebar), Some(cards)) = (layout.sidebar, cards) {
            let list = &cards.list;
            if let Some((up, down)) = arrows {
                for (rect, label, enabled) in [
                    (up, "▲", list.scroll_offset > 0.),
                    (down, "▼", list.scroll_offset < list.max_scroll),
                ] {
                    self.push_chrome_line(ChromeLineSpec {
                        text: label,
                        left: rect.x + rect.width * 0.33,
                        top: rect.y + (rect.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
                        max_w: rect.width * 0.67,
                        bounds: rect,
                        font_size_logical: CHROME_BTN_FONT_SIZE_LOGICAL,
                        line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
                        color: if enabled {
                            theme.text_primary
                        } else {
                            theme.border_unfocused
                        },
                        bold: false,
                    });
                }
            }
            let first_text = self.chrome_items.len();
            let first_glyph = self.toolbar_glyphs.len();
            for (row, rect) in list.rows[list.visible.clone()].iter().zip(&list.rects) {
                use crate::sidebar_content::SidebarRow;
                let status_label;
                let repository = matches!(row, SidebarRow::Repository(_));
                let (text, color, bold) = match row {
                    SidebarRow::Workspace(_) | SidebarRow::RailActions => continue,
                    SidebarRow::Agent(target, name, detail) => {
                        let color = if target.status.waiting() {
                            theme.status_busy
                        } else {
                            theme.text_primary
                        };
                        for (offset, text, color) in
                            [(0., name, color), (17., detail, theme.text_muted)]
                        {
                            self.push_chrome_line(ChromeLineSpec {
                                text,
                                bounds: *rect,
                                left: rect.x + 24. * s,
                                top: rect.y + offset * s,
                                max_w: (rect.width - 29. * s).max(1.),
                                font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL,
                                line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL,
                                color,
                                bold: offset == 0. && target.status.waiting(),
                            });
                        }
                        continue;
                    }
                    SidebarRow::AgentTeam(_, _, open) | SidebarRow::Disclosure(_, open) => {
                        let title = match row {
                            SidebarRow::AgentTeam(_, title, _) => title.as_str(),
                            SidebarRow::Disclosure(panel, _) => panel.title(),
                            _ => unreachable!(),
                        };
                        let glyph = if *open {
                            WorkbenchIcon::ChevronDown
                        } else {
                            WorkbenchIcon::ChevronRight
                        };
                        self.sidebar_glyph(glyph, *rect, rect.x + 4. * s, theme.text_muted);
                        self.push_chrome_line(ChromeLineSpec {
                            text: title,
                            bounds: *rect,
                            left: rect.x + 24. * s,
                            top: rect.y + (rect.height - CHROME_SUB_LINE_HEIGHT_LOGICAL * s) * 0.5,
                            max_w: (rect.width - 29. * s).max(1.),
                            font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL,
                            line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL,
                            color: theme.text_primary,
                            bold: false,
                        });
                        continue;
                    }
                    SidebarRow::Recap(entry) => {
                        self.recap_drawn = true;
                        if entry.pane.is_some()
                            && let Some(bounds) = rect.intersection(list.viewport)
                        {
                            self.recap_targets.push((bounds, entry.clone()));
                        }
                        (
                            &entry.label,
                            if state.recap.keyboard_row.as_ref() == Some(entry) {
                                theme.border_focused
                            } else {
                                theme.text_muted
                            },
                            false,
                        )
                    }
                    SidebarRow::Machine(text, target) => {
                        (text, theme.text_primary, target.workspace.is_none())
                    }
                    SidebarRow::Repository(text) => (text, theme.text_muted, false),
                    SidebarRow::Heading(text) => (text, theme.text_muted, true),
                    SidebarRow::Detail(text, None) | SidebarRow::PanelLine(_, text, None) => {
                        (text, theme.text_muted, false)
                    }
                    SidebarRow::Detail(text, Some(level))
                    | SidebarRow::PanelLine(_, text, Some(level)) => {
                        status_label = widget_status_label(*level, text);
                        (&status_label, external_status_color(*level, theme), false)
                    }
                };
                if repository {
                    self.sidebar_glyph(WorkbenchIcon::Folder, *rect, rect.x + 4. * s, color);
                }
                let inset = if repository { 24. } else { 5. } * s;
                self.push_chrome_line(ChromeLineSpec {
                    text,
                    bounds: *rect,
                    left: rect.x + inset,
                    top: rect.y + (rect.height - CHROME_SUB_LINE_HEIGHT_LOGICAL * s) * 0.5,
                    max_w: (rect.width - inset - 5. * s).max(1.),
                    font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL,
                    line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL,
                    color,
                    bold,
                });
            }
            for (idx, card) in cards.indices.iter().copied().zip(&cards.cards) {
                self.build_sidebar_workspace_text(&state.workspaces[idx], card, state, theme);
            }

            let clip = rect_to_bounds(list.viewport);
            self.toolbar_glyph_clips
                .push((first_glyph..self.toolbar_glyphs.len(), clip));
            for item in &mut self.chrome_items[first_text..] {
                item.clip_to(clip);
            }

            let new_btn = cards.list.new_workspace;
            if new_btn.y < sidebar.bottom() {
                self.sidebar_action(new_btn, WorkbenchIcon::Add, "Workspace", theme.text_primary);
            }
            let new_wt_btn = cards.list.new_worktree;
            if new_wt_btn.y < sidebar.bottom() {
                self.sidebar_action(
                    new_wt_btn,
                    WorkbenchIcon::Branch,
                    "Worktree",
                    theme.text_primary,
                );
            }
            for (control, icon, hovered) in [
                (
                    layout.sidebar_sharing,
                    WorkbenchIcon::Sharing,
                    state.hover.sidebar_sharing,
                ),
                (
                    layout.sidebar_activity,
                    WorkbenchIcon::Activity,
                    state.hover.sidebar_activity,
                ),
            ] {
                if let Some((_, rect)) = control {
                    self.sidebar_glyph(
                        icon,
                        rect,
                        rect.x + (rect.width - 14. * s) / 2.,
                        if hovered {
                            theme.text_primary
                        } else {
                            theme.text_muted
                        },
                    );
                }
            }
            if !list
                .rows
                .contains(&crate::sidebar_content::SidebarRow::RailActions)
            {
                self.build_sidebar_recap_text(state, theme, sidebar, cards);
            }
        }
    }

    fn build_sidebar_recap_text(
        &mut self,
        state: &AppState,
        theme: &Theme,
        sidebar: Rect,
        cards: &SidebarCards,
    ) {
        let Some(ws) = state.active_workspace() else {
            return;
        };
        let s = self.scale_factor;
        let sections = SidebarSections::new(
            ws,
            sidebar,
            cards.list.new_worktree.bottom(),
            cards.recap.len(),
            s,
        );
        let height = CHROME_SUB_LINE_HEIGHT_LOGICAL * s;
        let left = sidebar.x + 10. * s;
        let width = (sidebar.width - 20. * s).max(0.);
        if let Some(mut top) = sections.services_top {
            let service_title = if state.connection == crate::state::ConnectionState::Connected {
                "Workspace services"
            } else {
                "Last known services"
            };
            let glyph_width = self.cell_w * CHROME_SUB_FONT_SIZE_LOGICAL / self.font_size_logical;
            let columns = (width / glyph_width) as usize;
            for (index, label) in std::iter::once(service_title.to_owned())
                .chain(service_observations(ws, columns))
                .enumerate()
            {
                if top + height > sidebar.bottom() {
                    return;
                }
                self.push_chrome_line(ChromeLineSpec {
                    text: &label,
                    bounds: Rect::new(left, top, width, height),
                    left,
                    top,
                    max_w: width,
                    font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL,
                    line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL,
                    color: if index == 0 {
                        theme.text_primary
                    } else {
                        theme.text_muted
                    },
                    bold: false,
                });
                top += height;
            }
        }
        let Some(mut top) = sections.recap_top else {
            return;
        };
        let lines = &cards.recap;
        let title = recap_heading(lines);
        for (index, text) in std::iter::once(title)
            .chain(lines.iter().map(|row| row.label.as_str()))
            .enumerate()
        {
            if top + height > sidebar.bottom() {
                break;
            }
            let bounds = Rect::new(left, top, width, height);
            let selected = self.register_recap_target(state, lines, index, bounds);
            let max_chars = (width / (CHROME_SUB_FONT_SIZE_LOGICAL * s * 0.62)) as usize;
            let label = truncate_right_with_ellipsis(text, max_chars);
            self.push_chrome_line(ChromeLineSpec {
                text: &label,
                bounds,
                left,
                top,
                max_w: width,
                font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL,
                line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL,
                color: if selected {
                    theme.border_focused
                } else if index == 0 {
                    theme.text_primary
                } else {
                    theme.text_muted
                },
                bold: false,
            });
            self.recap_drawn |= index > 0;
            top += height;
        }
    }

    fn build_sidebar_workspace_text(
        &mut self,
        ws: &WorkspaceView,
        card: &Card,
        state: &AppState,
        theme: &Theme,
    ) {
        let s = self.scale_factor;
        let row_rect = card.rect;
        let is_active = state.active_workspace_id == Some(ws.id);
        let title = Rect::new(
            row_rect.x + 9. * s,
            row_rect.y + 5. * s,
            row_rect.width - 9. * s,
            19. * s,
        );
        self.sidebar_glyph(WorkbenchIcon::Folder, title, title.x, theme.text_muted);
        let left = row_rect.x + 29. * s;
        self.push_chrome_line(ChromeLineSpec {
            text: &card
                .condensed_title
                .clone()
                .unwrap_or_else(|| state.rail_title(ws)),
            left,
            top: title.y,
            max_w: card.title_width,
            bounds: Rect::new(left, title.y, card.title_width, title.height),
            font_size_logical: 14.,
            line_height_logical: 19.,
            color: theme.text_primary,
            bold: false,
        });

        let close = sidebar_workspace_close_rect(row_rect, s);
        self.sidebar_glyph(
            WorkbenchIcon::Close,
            close,
            close.x + (close.width - 14. * s) / 2.,
            theme.text_muted,
        );

        for badge in &card.badges {
            if badge.kind == BadgeKind::Branch {
                self.sidebar_glyph(
                    WorkbenchIcon::Branch,
                    badge.rect,
                    badge.rect.x - 20. * s,
                    badge.color,
                );
                let spec = ChromeLineSpec {
                    text: &badge.label,
                    left: badge.rect.x,
                    top: badge.rect.y,
                    max_w: badge.rect.width,
                    bounds: badge.rect,
                    font_size_logical: 11.,
                    line_height_logical: 16.,
                    color: badge.color,
                    bold: false,
                };
                if let Some(item) = self.build_chrome_text_in_family(
                    spec,
                    ChromeText::START,
                    glyphon::Family::Monospace,
                ) {
                    self.chrome_items.push(item);
                }
            } else if badge.kind == BadgeKind::FailedRun {
                self.sidebar_glyph(
                    WorkbenchIcon::ChevronRight,
                    badge.rect,
                    badge.rect.x + 3. * s,
                    badge.color,
                );
                let mut spec = sidebar_badge_line(badge, s);
                spec.left = badge.rect.x + 20. * s;
                spec.max_w = (badge.rect.right() - spec.left - 3. * s).max(0.);
                self.push_chrome_line(spec);
            } else {
                self.push_chrome_button(sidebar_badge_line(badge, s));
            }
        }
        if !card.full {
            return;
        }
        let status = Rect::new(
            row_rect.x + 41. * s,
            row_rect.y + 43. * s,
            card.status_width,
            16. * s,
        );
        self.push_chrome_line(ChromeLineSpec {
            text: &card.status,
            left: status.x,
            top: status.y,
            max_w: status.width,
            bounds: status,
            font_size_logical: 11.,
            line_height_logical: 16.,
            color: theme.text_muted,
            bold: false,
        });

        if let Some((bounds, location)) = &card.location {
            let spec = ChromeLineSpec {
                text: location,
                left: bounds.x,
                top: bounds.y,
                max_w: bounds.width,
                bounds: *bounds,
                font_size_logical: 11.,
                line_height_logical: 16.,
                color: theme.text_muted,
                bold: false,
            };
            if let Some(item) = self.build_chrome_text_in_family(
                spec,
                ChromeText::START,
                glyphon::Family::Monospace,
            ) {
                self.chrome_items.push(item);
            }
        }

        // Line 5 (active workspace only): truncated external status detail preview
        if is_active
            && row_rect.height >= crate::sidebar_content::workspace_card_height(ws) * s
            && let Some(preview) = active_external_detail_preview(ws)
        {
            let detail_left = left;
            let detail_max_w = (row_rect.right() - detail_left - 8.0 * s).max(1.0);
            let approx_char_w = (CHROME_BADGE_FONT_SIZE_LOGICAL * s * 0.62).max(1.0);
            let max_chars = ((detail_max_w / approx_char_w).floor() as usize).max(8);
            let truncated = truncate_right_with_ellipsis(&preview, max_chars);
            self.push_chrome_line(ChromeLineSpec {
                text: &truncated,
                left: detail_left,
                top: row_rect.y + 84.0 * s,
                max_w: detail_max_w,
                bounds: Rect::new(detail_left, row_rect.y + 84.0 * s, detail_max_w, 16.0 * s),
                font_size_logical: CHROME_BADGE_FONT_SIZE_LOGICAL,
                line_height_logical: CHROME_BADGE_LINE_HEIGHT_LOGICAL,
                color: theme.text_muted,
                bold: false,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::{collect_sidebar_quads, tests::make_state_with_agent_row};
    use daedalus_proto::{AgentState, ExternalStatus, PaneId, PaneRole, StatusLevel};

    #[test]
    fn workspace_disclosure_keeps_a_complete_label_when_actions_crowd_the_header() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            1440,
            900,
            1.,
            14.,
            None,
        );
        let (state, _) = make_state_with_agent_row();
        let mut layout = crate::layout::compute_layout(&crate::layout::LayoutInput {
            window_w: 1440.,
            window_h: 900.,
            scale_factor: 1.,
            cell_w: 8.,
            cell_h: 19.,
            sidebar_override: Some(true),
            has_top_banner: false,
            zoomed: false,
            focused_role: state.focused_role,
            runner_has_failure: false,
        });
        layout.enable_run_tests(1.);
        layout.enable_layout_button(1.);
        renderer.build_sidebar_toggle_text(&state, &layout, &Theme::dark(), None);
        let disclosure = renderer.chrome_items.last().unwrap();
        // Which complete label fits depends on the platform's font metrics.
        assert!(matches!(
            disclosure.buffer.lines[0].text(),
            "▾ Workspaces" | "▾ List" | "▾"
        ));
        let edge = layout.layout_button.unwrap().x;
        assert!(
            disclosure
                .buffer
                .layout_runs()
                .all(|run| disclosure.left + run.line_w <= edge)
        );
        let labels = workspace_disclosure_labels(false, Some("Orbit"), Some("feature/probe"), None);
        assert_eq!(labels[1].as_deref(), Some("▸ Orbit · feature/probe"));
        assert_eq!(labels[3].as_deref(), Some("▸ Orbit"));
    }

    #[test]
    fn workspaces_label_fits_beside_launch_and_tests_in_the_full_rail() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            1280,
            800,
            1.,
            14.,
            None,
        );
        let (state, mut layout) = make_state_with_agent_row();
        layout.workspace_header = Some(Rect::new(0., 0., 1280., 40.));
        layout.enable_launch_button(1.);
        layout.enable_run_tests(1.);
        renderer.build_sidebar_toggle_text(&state, &layout, &Theme::dark(), None);
        let launch = renderer
            .chrome_items
            .iter()
            .find(|item| item.buffer.lines[0].text() == "Launch")
            .unwrap();
        let end = launch.left + launch.buffer.layout_runs().next().unwrap().line_w;
        let edge = layout.sidebar_toggle.unwrap().right();
        assert!(edge - end >= 6., "Launch ends {} from the edge", edge - end);
        for name in ["Workspaces", "Run tests", "Launch"] {
            let item = renderer
                .chrome_items
                .iter()
                .find(|item| item.buffer.lines[0].text() == name)
                .unwrap();
            let actual = item.buffer.layout_runs().next().unwrap().line_w;
            let metrics = item.buffer.metrics();
            let full = renderer
                .build_chrome_text(
                    ChromeLineSpec {
                        text: name,
                        left: 0.,
                        top: 0.,
                        max_w: 200.,
                        bounds: Rect::new(0., 0., 200., 40.),
                        font_size_logical: metrics.font_size,
                        line_height_logical: metrics.line_height,
                        color: Theme::dark().text_primary,
                        bold: false,
                    },
                    ChromeText::START,
                )
                .unwrap();
            assert_eq!(
                actual,
                full.buffer.layout_runs().next().unwrap().line_w,
                "{name}"
            );
        }
    }

    #[test]
    fn narrow_service_rows_keep_health_and_host_port_visible() {
        use daedalus_proto::{ContainerHealth, PortMapping, PortSource};
        let (mut state, _) = make_state_with_agent_row();
        let ws = state.active_workspace_mut().unwrap();
        let name = "frontend-development-server";
        ws.containers = vec![ContainerHealth {
            name: name.into(),
            service: None,
            state: "running".into(),
            health: Some("unhealthy".into()),
            ports: vec![3100],
        }];
        ws.bound_ports = vec![PortMapping {
            host_port: 3100,
            container_port: Some(3000),
            service: Some(name.into()),
            source: PortSource::Docker,
        }];
        assert_eq!(
            service_observations(ws, 20),
            ["fronten… · unhealthy", "front… · bound :3100"]
        );
    }

    #[test]
    fn widget_rows_identify_status_level_even_when_every_publisher_label_matches() {
        for (level, severity) in [
            (StatusLevel::Info, "Info"),
            (StatusLevel::Ok, "OK"),
            (StatusLevel::Warn, "Warning"),
            (StatusLevel::Error, "Error"),
        ] {
            assert_eq!(
                widget_status_label(level, "build · check"),
                format!("{severity} · build · check")
            );
        }
    }

    #[test]
    fn failed_run_action_takes_priority_and_leaves_room_for_the_workspace_name() {
        let (mut state, _) = make_state_with_agent_row();
        let agent = state.workspaces[0].panes[0];
        let mut runner = state.panes[&agent].summary.clone();
        runner.id = PaneId::new();
        runner.role = PaneRole::Runner;
        runner.last_exit_code = Some(0);
        state.register_pane(runner.clone(), false);
        runner.id = PaneId::new();
        runner.last_exit_code = Some(12);
        state.register_pane(runner, false);

        for (scale, theme) in [1.0, 1.5, 2.0].into_iter().flat_map(|scale| {
            [
                Theme::dark(),
                Theme::from_preset(crate::theme::ThemeName::DaedalusLight),
            ]
            .map(|theme| (scale, theme))
        }) {
            let sidebar = Rect::new(0., 0., 240. * scale, 400. * scale);
            let cards = SidebarCards::new(&state, sidebar, scale, &theme, None);
            let card = &cards.cards[0];
            let badge = &card.badges[0];
            assert_eq!(badge.kind, BadgeKind::FailedRun);
            assert_eq!(badge.label, "Failed");
            assert_eq!(badge.color, theme.status_err);
            assert!(!badge.bold);
            assert_eq!(sidebar_badge_line(badge, scale).font_size_logical, 11.);
            let mut quads = Vec::new();
            collect_sidebar_quads(&mut quads, &state, sidebar, &theme, scale, scale, &cards);
            let rect = badge.rect;
            assert!(
                quads
                    .iter()
                    .all(|quad| quad.rect != [rect.x, rect.y, rect.width, rect.height])
            );
            assert_eq!(
                badge.rect,
                crate::layout::sidebar_failed_run_rect(card.rect, scale)
            );
            assert!(card.rect.x + 29. * scale + card.title_width < badge.rect.x);
            assert!(badge.rect.right() <= sidebar_workspace_close_rect(card.rect, scale).x);
        }
    }

    #[test]
    fn sidebar_cards_keep_labels_and_backdrops_together_at_both_sizes() {
        let (mut state, _) = make_state_with_agent_row();
        let theme = Theme::dark();
        let full = Rect::new(0.0, 0.0, 240.0, 400.0);
        let compact = Rect {
            height: 140.0,
            ..full
        };
        for sidebar in [full, compact] {
            let cards = SidebarCards::new(&state, sidebar, 1.0, &theme, None);
            assert!(cards.cards[0].badges.is_empty());
            assert_eq!(cards.cards[0].title_width, cards.cards[0].rect.width - 61.0);
        }
        let ws = state.active_workspace_mut().unwrap();
        ws.git_branch = Some("main".into());
        let agent = ws.panes[0];
        let summary = &mut state.panes.get_mut(&agent).unwrap().summary;
        summary.agent_state = Some(AgentState::WaitingForApproval);
        let mut runner = summary.clone();
        runner.id = PaneId::new();
        runner.role = PaneRole::Runner;
        runner.last_exit_code = Some(0);
        state.register_pane(runner, false);
        let ws = state.active_workspace_mut().unwrap();
        for label in ["old", "second", "last"] {
            ws.external_statuses.push(ExternalStatus {
                pane_id: None,
                sequence: None,
                source: "ci".into(),
                level: StatusLevel::Ok,
                label: label.into(),
                detail: None,
                updated_at_ms: 1,
            });
        }

        for (sidebar, full_size) in [(full, true), (compact, false)] {
            let cards = SidebarCards::new(&state, sidebar, 1.0, &theme, None);
            let card = &cards.cards[0];
            assert!(card.full);
            let result = &card.badges[0];
            assert_eq!(result.kind, BadgeKind::Runner);
            assert_eq!(result.label, "Passed");
            assert!(!result.bold);
            assert_eq!(sidebar_badge_line(result, 1.0).font_size_logical, 11.);
            assert!(card.rect.x + 29. + card.title_width < result.rect.x);
            assert!(result.rect.right() <= sidebar_workspace_close_rect(card.rect, 1.).x);
            assert_eq!(card.status, "Needs reply");
            assert_eq!(card.badges[1].kind, BadgeKind::Branch);
            if full_size {
                assert_eq!(card.badges.len(), 4);
                assert_eq!(
                    card.rect.height,
                    crate::layout::SIDEBAR_ROW_LOGICAL_HEIGHT + 20.
                );
                assert!(card.badges[2].label.ends_with("second"));
                assert!(card.badges[3].label.ends_with("last"));
            } else {
                assert_eq!(card.badges.len(), 2);
            }
            let mut quads = Vec::new();
            collect_sidebar_quads(&mut quads, &state, sidebar, &theme, 1.0, 1.0, &cards);
            for badge in &card.badges {
                let line = sidebar_badge_line(badge, 1.0);
                if badge.kind == BadgeKind::External {
                    assert!(!line.bold);
                    assert_eq!(line.font_size_logical, 11.);
                }
                let rect = line.bounds;
                assert_eq!(line.text, badge.label);
                assert!(rect.contains(line.left, line.top));
                assert!(rect.bottom() <= card.rect.bottom());
                let shaped_backdrop = quads.iter().any(|quad| {
                    quad.rect == [rect.x, rect.y, rect.width, rect.height]
                        && quad.color == theme.bg_pane.to_array()
                });
                assert_eq!(shaped_backdrop, badge.kind == BadgeKind::Docker);
            }
        }
    }
}
