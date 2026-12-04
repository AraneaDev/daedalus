use super::TextRenderer;
use super::{
    AppState, CHROME_BADGE_FONT_SIZE_LOGICAL, CHROME_BADGE_LINE_HEIGHT_LOGICAL,
    CHROME_BTN_FONT_SIZE_LOGICAL, CHROME_FONT_SIZE_LOGICAL, CHROME_LINE_HEIGHT_LOGICAL,
    CHROME_SUB_FONT_SIZE_LOGICAL, CHROME_SUB_LINE_HEIGHT_LOGICAL, ChromeLineSpec, Rect, Theme,
    WorkspaceLayout, truncate_right_with_ellipsis,
};
use crate::layout::{PaneRect, sidebar_workspace_close_rect};
use crate::renderer::sidebar::{Badge, BadgeKind, Card, SidebarSections};
use crate::renderer::workbench_icons::WorkbenchIcon;
use crate::renderer::{SidebarCards, active_external_detail_preview, banner_appearance};
use crate::state::WorkspaceView;
use daedalus_proto::PaneRole;

mod footer;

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
    use daedalus_proto::StatusLevel;
    let severity = match level {
        StatusLevel::Info => "Info",
        StatusLevel::Ok => "OK",
        StatusLevel::Warn => "Warning",
        StatusLevel::Error => "Error",
    };
    format!("{severity} · {text}")
}

fn compact_service_summary(
    ports: usize,
    containers: usize,
    connection: crate::state::ConnectionState,
) -> Option<String> {
    if ports == 0 && containers == 0 {
        return None;
    }
    let prefix = if connection == crate::state::ConnectionState::Connected {
        ""
    } else {
        "Last known · "
    };
    let port_label = if ports == 1 {
        "listening port"
    } else {
        "listening ports"
    };
    let container_label = if containers == 1 {
        "container"
    } else {
        "containers"
    };
    Some(format!(
        "{prefix}{ports} {port_label} · {containers} {container_label}"
    ))
}

fn service_observations(ws: &WorkspaceView, columns: usize) -> Vec<String> {
    let mut lines: Vec<_> = ws
        .containers
        .iter()
        .map(|container| {
            let name = container.service.as_ref().unwrap_or(&container.name);
            let status = container.health.as_ref().unwrap_or(&container.state);
            super::label_with_trailing_detail(name, status, columns)
        })
        .collect();
    for port in &ws.bound_ports {
        let label = port.service.as_deref().unwrap_or("Port");
        lines.push(super::label_with_trailing_detail(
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

fn recap_heading(rows: &[crate::recap::RecapEntry]) -> &'static str {
    if rows.iter().any(|row| row.pane.is_some()) {
        if cfg!(target_os = "macos") {
            "Since you left · ⌘⇧Y"
        } else {
            "Since you left · Ctrl+Shift+Y"
        }
    } else {
        "Since you left"
    }
}

impl TextRenderer {
    pub(super) fn build_chrome_items(
        &mut self,
        state: &AppState,
        layout: &WorkspaceLayout,
        theme: &Theme,
        cards: Option<&SidebarCards>,
    ) {
        self.build_persistence_notice(state, layout, theme);
        self.build_sidebar_toggle_text(state, layout, theme, cards);
        self.build_sidebar_text(state, layout, theme, cards);
        self.build_compact_recap_text(state, layout, theme);
        self.build_footer_text(state, layout, theme);
        let s = self.scale_factor;
        if let (Some(tab), Some(image)) = (layout.preview_tab, state.image_preview_tab()) {
            let label = Rect {
                width: tab.close.x - tab.rect.x,
                ..tab.rect
            };
            let ink = if image.selected {
                theme.text_primary
            } else {
                theme.text_muted
            };
            self.sidebar_action(label, WorkbenchIcon::Image, image.name(), ink);
            self.sidebar_glyph(
                WorkbenchIcon::Close,
                tab.close,
                tab.close.x + (tab.close.width - 14. * s) * 0.5,
                theme.text_muted,
            );
        }
        for &(role, rect) in &layout.insight_rows {
            if let Some(text) = state.focused_widget_label(role) {
                self.push_chrome_line(ChromeLineSpec {
                    text: &text,
                    left: rect.x + 10. * s,
                    top: rect.y + (rect.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
                    bounds: rect,
                    max_w: (rect.width - 18. * s).max(1.),
                    font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL,
                    line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
                    color: if role == PaneRole::Runner && state.widget_diagnostic().is_some() {
                        theme.status_err
                    } else {
                        theme.text_muted
                    },
                    bold: false,
                });
            }
        }

        let split_names = state
            .active_workspace()
            .filter(|_| !state.zoomed)
            .map_or_else(Vec::new, |workspace| state.terminal_names(workspace));
        for pane_rect in &layout.panes {
            if state.active_workspace_id.is_some() {
                self.build_pane_header_text(pane_rect, state, theme, layout, &split_names);
            }
            self.build_empty_pane_text(state, pane_rect, theme);
            if let Some(footer) = pane_rect.terminal_footer
                && let Some(pane) = state.pane_for_role(pane_rect.role)
            {
                let mut label = if pane.grid_dimensions().is_some() {
                    format!("{} × {}", pane_rect.cols, pane_rect.rows)
                } else {
                    "Loading terminal…".into()
                };
                if let Some(details) =
                    super::pane_header::split_pane_details(state, layout, pane_rect, pane)
                {
                    label.push_str(" · ");
                    label.push_str(&details);
                }
                let spec = ChromeLineSpec {
                    text: &label,
                    left: footer.x + 8. * s,
                    top: footer.y + (footer.height - 17. * s) * 0.5,
                    bounds: footer,
                    max_w: footer.width - 16. * s,
                    font_size_logical: 12.,
                    line_height_logical: 17.,
                    color: theme.text_muted,
                    bold: false,
                };
                if let Some(item) =
                    self.build_chrome_text_in_family(spec, false, false, glyphon::Family::Monospace)
                {
                    self.chrome_items.push(item);
                }
            }
        }
    }

    fn sidebar_glyph(
        &mut self,
        icon: WorkbenchIcon,
        rect: Rect,
        left: f32,
        ink: crate::theme::Rgba,
    ) {
        let size = 14. * self.scale_factor;
        if rect.width >= size && rect.height >= size {
            self.workspace_glyph(icon, left, rect.y + (rect.height - size) / 2., size, ink);
        }
    }

    fn sidebar_action(
        &mut self,
        rect: Rect,
        icon: WorkbenchIcon,
        label: &str,
        ink: crate::theme::Rgba,
    ) {
        let s = self.scale_factor;
        self.sidebar_glyph(icon, rect, rect.x + 4. * s, ink);
        let inset = 23. * s;
        self.push_chrome_line(ChromeLineSpec {
            text: label,
            left: rect.x + inset,
            top: rect.y + (rect.height - CHROME_SUB_LINE_HEIGHT_LOGICAL * s) * 0.5,
            max_w: (rect.width - inset).max(0.),
            bounds: rect,
            font_size_logical: 13.,
            line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL,
            color: ink,
            bold: false,
        });
    }

    fn build_sidebar_toggle_text(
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
                        if state.zoomed { "Split" } else { "Focus" },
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
                if let Some(item) = self.build_chrome_item(spec, false)
                    && item.buffer.layout_runs().all(|run| run.line_w <= max_w)
                {
                    self.chrome_items.push(item);
                    break;
                }
            }
        }
    }

    fn build_sidebar_text(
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
                    SidebarRow::Disclosure(panel, open) => {
                        let glyph = if *open {
                            WorkbenchIcon::ChevronDown
                        } else {
                            WorkbenchIcon::ChevronRight
                        };
                        self.sidebar_glyph(glyph, *rect, rect.x + 4. * s, theme.text_muted);
                        self.push_chrome_line(ChromeLineSpec {
                            text: panel.title(),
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
                    SidebarRow::Repository(text) => (text, theme.text_muted, false),
                    SidebarRow::Heading(text) => (text, theme.text_muted, true),
                    SidebarRow::Detail(text, None) | SidebarRow::PanelLine(_, text, None) => {
                        (text, theme.text_muted, false)
                    }
                    SidebarRow::Detail(text, Some(level))
                    | SidebarRow::PanelLine(_, text, Some(level)) => {
                        status_label = widget_status_label(*level, text);
                        (
                            &status_label,
                            super::super::external_status_color(*level, theme),
                            false,
                        )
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

            let clip = super::rect_to_bounds(list.viewport);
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
                    state.hovered_sidebar_sharing,
                ),
                (
                    layout.sidebar_activity,
                    WorkbenchIcon::Activity,
                    state.hovered_sidebar_activity,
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

    fn register_recap_target(
        &mut self,
        state: &AppState,
        rows: &[crate::recap::RecapEntry],
        line: usize,
        bounds: Rect,
    ) -> bool {
        let Some(row) = line
            .checked_sub(1)
            .and_then(|i| rows.get(i))
            .filter(|row| row.pane.is_some())
        else {
            return false;
        };
        self.recap_targets.push((bounds, row.clone()));
        state.recap.keyboard_row.as_ref() == Some(row)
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

    fn build_compact_recap_text(
        &mut self,
        state: &AppState,
        layout: &WorkspaceLayout,
        theme: &Theme,
    ) {
        let s = self.scale_factor;
        if let Some(rect) = layout.compact_recap
            && let Some(ws) = state.active_workspace()
        {
            let mut rows = state.recap_rows(ws);
            if rows.iter().any(|entry| entry.pane.is_some()) {
                rows.retain(|entry| entry.pane.is_some());
                rows.truncate(2);
            }
            let mut lines = vec![recap_heading(&rows).to_owned()];
            lines.extend(rows.iter().map(|row| row.label.clone()));
            if let Some(summary) =
                compact_service_summary(ws.bound_ports.len(), ws.containers.len(), state.connection)
            {
                lines.push(summary);
            }
            let step = CHROME_SUB_LINE_HEIGHT_LOGICAL * s;
            for (i, text) in lines.iter().enumerate() {
                let top = rect.y + 3. * s + i as f32 * step;
                if top + step > rect.bottom() {
                    break;
                }
                let selected = self.register_recap_target(
                    state,
                    &rows,
                    i,
                    Rect::new(rect.x, top, rect.width, step),
                );
                self.recap_drawn |= i > 0;
                self.push_chrome_line(ChromeLineSpec {
                    text,
                    bounds: rect,
                    top,
                    left: rect.x + 8. * s,
                    max_w: (rect.width - 16. * s).max(1.),
                    font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL,
                    line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL,
                    color: if selected || i == 0 {
                        theme.border_focused
                    } else {
                        theme.text_primary
                    },
                    bold: false,
                });
            }
        }
    }

    fn build_persistence_notice(
        &mut self,
        state: &AppState,
        layout: &WorkspaceLayout,
        theme: &Theme,
    ) {
        use crate::layout::{
            PERSISTENCE_NOTICE_HORIZONTAL_INSET, PERSISTENCE_NOTICE_LINE_HEIGHT,
            PERSISTENCE_NOTICE_VERTICAL_INSET,
        };
        let (Some(notice), Some(message)) =
            (layout.persistence_notice, state.persistence_warning())
        else {
            return;
        };
        let s = self.scale_factor;
        let inset = PERSISTENCE_NOTICE_HORIZONTAL_INSET * s;
        let top = notice.y + PERSISTENCE_NOTICE_VERTICAL_INSET * s;
        let height = (notice.height - (2. * PERSISTENCE_NOTICE_VERTICAL_INSET + 1.) * s).max(0.);
        let spec = ChromeLineSpec {
            text: message,
            left: notice.x + inset,
            top,
            max_w: notice.width - 2. * inset,
            bounds: Rect::new(notice.x, top, notice.width, height),
            font_size_logical: 13.,
            line_height_logical: PERSISTENCE_NOTICE_LINE_HEIGHT,
            color: theme.status_busy,
            bold: false,
        };
        if let Some(item) = self.build_chrome_text(spec, false, true) {
            self.chrome_items.push(item);
        }
    }

    pub(super) fn build_banner_text(
        &mut self,
        state: &AppState,
        layout: &WorkspaceLayout,
        theme: &Theme,
    ) {
        let s = self.scale_factor;

        if let Some(banner) = layout.banner
            && let (_, Some((msg, color))) = banner_appearance(state, theme)
            && !msg.is_empty()
        {
            let icon = if msg == crate::state::WIDGET_ACTION_PROGRESS {
                Some(WorkbenchIcon::Activity)
            } else {
                state.toast_widget_level.map(|_| WorkbenchIcon::Output)
            };
            let inset = if icon.is_some() { 31. } else { 10. } * s;
            if let Some(icon) = icon {
                self.modal_icon(
                    icon,
                    Rect::new(banner.x + 10. * s, banner.y, 14. * s, banner.height),
                    14. * s,
                    color,
                );
            }
            self.push_modal_line(ChromeLineSpec {
                text: &msg,
                left: banner.x + inset,
                top: banner.y + (banner.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
                max_w: banner.width - inset - 10. * s,
                bounds: banner,
                font_size_logical: if icon.is_some() {
                    13.
                } else {
                    CHROME_FONT_SIZE_LOGICAL
                },
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
                color,
                bold: icon.is_none(),
            });
        }
    }

    fn build_empty_pane_text(&mut self, state: &AppState, pane_rect: &PaneRect, theme: &Theme) {
        let s = self.scale_factor;
        if let Some((title, hint)) = state.terminal_guidance(pane_rect.role) {
            let body = pane_rect.viewport;
            let inset = 8.0 * s;
            let mut top = body.y + inset;
            for (text, bold) in [(title, true)]
                .into_iter()
                .chain(hint.map(|hint| (hint, false)))
            {
                if top + CHROME_LINE_HEIGHT_LOGICAL * s > body.bottom() {
                    break;
                }
                self.push_chrome_line(ChromeLineSpec {
                    text,
                    bounds: body,
                    left: body.x + inset,
                    top,
                    max_w: (body.width - 2.0 * inset).max(1.0),
                    font_size_logical: CHROME_FONT_SIZE_LOGICAL,
                    line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
                    color: if bold {
                        theme.text_primary
                    } else {
                        theme.text_muted
                    },
                    bold,
                });
                top += CHROME_LINE_HEIGHT_LOGICAL * s;
            }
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
            text: card.condensed_title.as_deref().unwrap_or(&ws.name),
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
                if let Some(item) =
                    self.build_chrome_text_in_family(spec, false, false, glyphon::Family::Monospace)
                {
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
            if let Some(item) =
                self.build_chrome_text_in_family(spec, false, false, glyphon::Family::Monospace)
            {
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
    use daedalus_proto::{AgentState, ExternalStatus, PaneId, StatusLevel};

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
        assert!(matches!(disclosure.buffer.lines[0].text(), "▾ List" | "▾"));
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
        for name in ["Workspaces", "Run tests", "Launch"] {
            let item = renderer
                .chrome_items
                .iter()
                .find(|item| item.buffer.lines[0].text() == name)
                .unwrap();
            let actual = item.buffer.layout_runs().next().unwrap().line_w;
            let metrics = item.buffer.metrics();
            let full = renderer
                .build_chrome_item(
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
                    false,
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
    fn chrome_and_feedback_use_separate_text_passes_at_both_widths() {
        use crate::layout::{LayoutInput, compute_layout};
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            1200,
            800,
            1.,
            14.,
            None,
        );
        let theme = Theme::dark();
        let (mut state, _) = make_state_with_agent_row();
        state.focused_role = PaneRole::Runner;
        state.toast = Some((
            "Workspace refreshed".into(),
            false,
            std::time::Instant::now(),
        ));
        for width in [1200., 430.] {
            let layout = compute_layout(&LayoutInput {
                window_w: width,
                window_h: 800.,
                scale_factor: 1.,
                cell_w: 8.,
                cell_h: 19.,
                sidebar_override: None,
                has_top_banner: true,
                zoomed: width < 500.,
                focused_role: state.focused_role,
                runner_has_failure: false,
            });
            let cards = layout
                .sidebar
                .map(|rect| SidebarCards::new(&state, rect, 1., &theme, None));
            renderer.chrome_items.clear();
            renderer.toolbar_glyphs.clear();
            renderer.recap_drawn = false;
            renderer.build_chrome_items(&state, &layout, &theme, cards.as_ref());
            let labels: Vec<_> = renderer
                .chrome_items
                .iter()
                .map(|item| item.buffer.lines[0].text())
                .collect();
            let index = |label| {
                labels
                    .iter()
                    .position(|text| *text == label)
                    .unwrap_or_else(|| panic!("Missing {label} at {width}px in {labels:?}"))
            };
            assert_eq!(labels.contains(&"Workspace"), width > 500.);
            assert_eq!(
                renderer
                    .toolbar_glyphs
                    .iter()
                    .any(|glyph| glyph.id == WorkbenchIcon::Add as u16),
                width > 500.,
            );
            if width > 500. {
                assert!(index("Workspace services") < index("No service observations"));
                assert!(index("No service observations") < index("Since you left"));
            }
            assert!(index("Since you left") < index("No runner terminal open"));
            assert!(!labels.contains(&"Workspace refreshed"));
            renderer.modal_items.clear();
            renderer.build_banner_text(&state, &layout, &theme);
            assert_eq!(
                renderer.modal_items[0].buffer.lines[0].text(),
                "Workspace refreshed"
            );
            assert!(renderer.recap_drawn);
        }
    }

    #[test]
    fn workspace_toast_text_cannot_overlap_settings_on_wide_or_compact_layouts() {
        use crate::layout::{LayoutInput, compute_layout};
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            1200,
            800,
            1.,
            14.,
            None,
        );
        let (mut state, _) = make_state_with_agent_row();
        state.connection = crate::state::ConnectionState::Connected;
        state.show_toast("Background workspace notice", true);
        let theme = Theme::dark();
        for width in [320., 1200.] {
            let layout = compute_layout(&LayoutInput {
                window_w: width,
                window_h: 600.,
                scale_factor: 1.,
                cell_w: 8.,
                cell_h: 19.,
                sidebar_override: None,
                has_top_banner: true,
                zoomed: width < 500.,
                focused_role: state.focused_role,
                runner_has_failure: false,
            });
            state.settings.open = true;
            renderer.modal_items.clear();
            renderer.build_banner_text(&state, &layout, &theme);
            assert!(renderer.modal_items.is_empty());
            state.settings.open = false;
            renderer.build_banner_text(&state, &layout, &theme);
            assert_eq!(
                renderer.modal_items[0].buffer.lines[0].text(),
                "Background workspace notice"
            );
        }
    }

    #[test]
    fn narrow_persistence_notice_wraps_full_warning_separately_from_error() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            280,
            600,
            1.,
            14.,
            None,
        );
        let (mut state, _) = make_state_with_agent_row();
        state.persistence_health =
            Some(daedalus_proto::PersistenceHealth::TemporarySnapshotRejected);
        state.show_toast("Save failed", true);
        let theme = Theme::dark();
        let mut layout = crate::layout::compute_layout(&crate::layout::LayoutInput {
            window_w: 280.,
            window_h: 600.,
            scale_factor: 1.,
            cell_w: 8.,
            cell_h: 19.,
            sidebar_override: None,
            has_top_banner: true,
            zoomed: true,
            focused_role: state.focused_role,
            runner_has_failure: false,
        });
        let warning = state.persistence_warning().unwrap();
        let notice =
            crate::layout::persistence_notice_rect(Rect::new(0., 0., 280., 600.), 1., warning);
        layout.persistence_notice = Some(notice);
        renderer.build_persistence_notice(&state, &layout, &theme);
        renderer.build_banner_text(&state, &layout, &theme);
        let warning_item = renderer.chrome_items.first().unwrap();
        let error_item = renderer.modal_items.first().unwrap();
        assert_eq!(error_item.buffer.lines[0].text(), "Save failed");
        assert_eq!(
            error_item.default_color,
            theme.status_err.to_glyphon_color()
        );
        assert_eq!(warning_item.buffer.lines[0].text(), warning);
        assert_eq!(
            warning_item.default_color,
            theme.status_busy.to_glyphon_color()
        );
        let lines: Vec<_> = warning_item.buffer.layout_runs().collect();
        assert!(lines.len() > 1);
        assert!(
            lines
                .iter()
                .all(|line| warning_item.left + line.line_w <= 280.)
        );
        assert_eq!(
            lines.last().unwrap().glyphs.last().unwrap().end,
            warning.len()
        );
        assert!(notice.bottom() < error_item.top);
    }

    #[test]
    fn compact_service_counts_mark_cached_observations_when_disconnected() {
        use crate::state::ConnectionState::{Connected, Connecting, Reconnecting};
        assert_eq!(
            compact_service_summary(1, 1, Connected).as_deref(),
            Some("1 listening port · 1 container")
        );
        for connection in [Connecting, Reconnecting] {
            assert_eq!(
                compact_service_summary(1, 1, connection).as_deref(),
                Some("Last known · 1 listening port · 1 container")
            );
            assert_eq!(compact_service_summary(0, 0, connection), None);
        }
    }

    #[test]
    fn a_connection_without_a_workspace_list_waits_before_showing_creation_guidance() {
        let mut state = AppState::new();
        state.connection = crate::state::ConnectionState::Connected;
        assert_eq!(state.terminal_guidance(PaneRole::Agent), None);
    }

    #[test]
    fn empty_terminal_guidance_tracks_workspace_and_focused_role() {
        let (mut state, _) = make_state_with_agent_row();
        let id = state.focused_pane_id().unwrap();
        assert_eq!(state.terminal_guidance(PaneRole::Agent), None);
        assert_eq!(state.terminal_guidance(PaneRole::Runner), None);
        state.focused_role = PaneRole::Runner;
        assert_eq!(
            state.terminal_guidance(PaneRole::Runner).unwrap().0,
            "No runner terminal open",
        );
        state.active_workspace_mut().unwrap().default_panes_pending = Some(false);
        state.remove_session(id);
        assert_eq!(
            state.terminal_guidance(PaneRole::Runner),
            Some((
                "No terminals open",
                Some("Choose Launch to start a session.")
            )),
        );
    }

    #[test]
    fn empty_terminal_guidance_tracks_default_terminal_startup_and_connection() {
        let (mut state, _) = make_state_with_agent_row();
        let id = state.focused_pane_id().unwrap();
        state.remove_session(id);
        let workspace = state.active_workspace_mut().unwrap();
        workspace.default_panes_pending = Some(true);
        let workspace_id = workspace.id;
        assert_eq!(
            state.terminal_guidance(PaneRole::Agent),
            Some((
                "Default terminals are still pending",
                Some("Choose Launch → Start default terminals.")
            ))
        );
        assert!(state.mark_workspace_spawning(workspace_id));
        assert_eq!(
            state.terminal_guidance(PaneRole::Agent),
            Some(("Starting terminals…", None))
        );
        state.finish_workspace_spawning(workspace_id, true);
        state.connection = crate::state::ConnectionState::Reconnecting;
        assert_eq!(state.terminal_guidance(PaneRole::Agent), None);
        state.connection = crate::state::ConnectionState::Connected;
        // An empty list from the daemon confirms the last workspace has closed.
        state.set_workspaces(Vec::new());
        assert_eq!(
            state.terminal_guidance(PaneRole::Agent),
            Some((
                "No workspaces open",
                Some("Choose Workspaces → + Workspace.")
            ))
        );
    }

    #[test]
    fn recap_quotes_agent_pane_changes_and_ignores_old_frames() {
        use crate::bridge::UiEvent;
        use daedalus_proto::{Cell, GridDelta, GridRow, ServerEvent};
        let (mut state, _) = make_state_with_agent_row();
        let ws = state.active_workspace().unwrap();
        let id = ws.id;
        let pane_id = ws.panes[0];
        let event = |seq, text: &str| {
            UiEvent::ServerEvent(ServerEvent::GridDelta(GridDelta {
                terminal_modes: Default::default(),
                activity: None,
                insight: None,
                pane_id,
                seq,
                cols: 20,
                rows: 5,
                cursor: Default::default(),
                dirty_rows: vec![GridRow {
                    links: Vec::new(),
                    wraps: false,
                    wrap_column: None,
                    row_index: 0,
                    abs_row: 0,
                    cells: vec![Cell {
                        text: text.into(),
                        ..Default::default()
                    }],
                }],
                history_generation: 0,
                scrollback_len: None,
            }))
        };
        state.recap.select(Some(id));
        state.recap.focus(false);
        state.panes.get_mut(&pane_id).unwrap().last_seq = 4;
        state
            .recap
            .observe(&event(5, "Build passed"), &state.workspaces, &state.panes);
        state
            .recap
            .observe(&event(3, "obsolete"), &state.workspaces, &state.panes);
        state.recap.observe(
            &UiEvent::ServerEvent(ServerEvent::CommandFinished {
                pane_id,
                command: None,
                exit_code: 0,
                has_failure_trace: false,
            }),
            &state.workspaces,
            &state.panes,
        );
        state.recap.focus(true);
        assert!(
            state
                .recap
                .entries(id)
                .iter()
                .all(|row| row.pane == Some(pane_id))
        );
        assert_eq!(
            state.recap.lines(id),
            ["Agent terminal · Build passed", "agent command · exit 0"]
        );
    }

    #[test]
    fn recap_replay_cannot_quote_a_row_redrawn_after_the_recorded_frame() {
        use daedalus_proto::{ActivityEntry, ActivityKind};
        let (mut state, _) = make_state_with_agent_row();
        let pane = state.panes.values().next().unwrap();
        let pane_id = pane.summary.id;
        let entry = ActivityEntry {
            seq: 3,
            at_ms: 0,
            kind: ActivityKind::AgentOutput {
                pane_id,
                abs_row: 0,
                history_generation: pane.history_generation,
                pane_seq: pane.last_seq,
            },
        };
        assert_eq!(
            crate::recap::activity_excerpt(&entry, &state.panes).as_deref(),
            Some("Agent terminal · abc")
        );
        state.panes.get_mut(&pane_id).unwrap().last_seq += 1;
        assert!(crate::recap::activity_excerpt(&entry, &state.panes).is_none());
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
    fn repository_headers_and_widget_rows_share_geometry_with_pointer_targets() {
        use crate::layout::{HitTarget, hit_test};
        use crate::sidebar_content::{SidebarContent, SidebarRow};
        use daedalus_proto::{SidebarWidget, WorkspaceManifest};
        use std::sync::Arc;
        let (state, mut layout) = make_state_with_agent_row();
        let mut main = state.workspaces[0].clone();
        main.project.repository = Some("/one/api".into());
        main.project.tools = vec!["Cargo".into(), "npm".into()];
        main.manifest = Some(WorkspaceManifest {
            sidebar_widgets: vec![SidebarWidget {
                title: "Checks".into(),
                provider: "ci".into(),
                statuses: vec!["build".into(), "test".into()],
            }],
            ..Default::default()
        });
        main.external_statuses.push(ExternalStatus {
            source: "ci.build".into(),
            label: "passed".into(),
            level: StatusLevel::Ok,
            detail: None,
            updated_at_ms: 0,
        });
        let mut other = main.clone();
        other.project.repository = Some("/two/api".into());
        other.manifest = None;
        let mut linked = main.clone();
        linked.external_statuses.clear();
        let mut standalone = other.clone();
        standalone.project.repository = None;
        let workspaces = [main, other, linked, standalone];
        let sidebar = Rect::new(0., 0., 240., 1200.);
        let scene = Arc::new(SidebarContent::for_workspaces(&workspaces, sidebar, 0., 1.));
        let indices: Vec<_> = scene
            .rows
            .iter()
            .filter_map(|row| match row {
                SidebarRow::Workspace(i) => Some(*i),
                _ => None,
            })
            .collect();
        assert_eq!(indices, [0, 2, 1, 3]);
        // Shared directory prefixes no longer consume sidebar space.
        assert_eq!(scene.rows[0], SidebarRow::Repository("one/api".into()));
        assert!(
            scene
                .rows
                .contains(&SidebarRow::Repository("two/api".into()))
        );
        assert!(
            scene
                .rows
                .contains(&SidebarRow::Detail("Cargo · npm".into(), None))
        );
        assert!(scene.rows.contains(&SidebarRow::Detail(
            "build · passed".into(),
            Some(StatusLevel::Ok)
        )));
        assert!(
            scene
                .rows
                .contains(&SidebarRow::Detail("build · No report".into(), None))
        );
        assert!(
            scene
                .rows
                .contains(&SidebarRow::Detail("test · No report".into(), None))
        );
        layout.sidebar = Some(sidebar);
        layout.sidebar_content = Some(scene.clone());
        for (row, rect) in scene.rows.iter().zip(&scene.rects) {
            let target = hit_test(&layout, 4, 1., 8., 16., rect.x + 3., rect.y + 2.);
            if let SidebarRow::Workspace(i) = row {
                assert_eq!(target, HitTarget::SidebarWorkspace(*i));
                let close = sidebar_workspace_close_rect(*rect, 1.);
                assert_eq!(
                    hit_test(&layout, 4, 1., 8., 16., close.x + 1., close.y + 1.),
                    HitTarget::SidebarWorkspaceClose(*i)
                );
            } else {
                assert_eq!(target, HitTarget::None);
            }
        }
        let short = Rect {
            height: 160.,
            ..sidebar
        };
        let last = SidebarContent::for_workspaces(&workspaces, short, f32::MAX, 1.);
        assert_eq!(last.visible.end, last.rows.len());
        assert!(last.arrows.is_some());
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
