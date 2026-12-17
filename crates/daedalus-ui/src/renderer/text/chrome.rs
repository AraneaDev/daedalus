use super::{
    AppState, CHROME_FONT_SIZE_LOGICAL, CHROME_LINE_HEIGHT_LOGICAL, CHROME_SUB_FONT_SIZE_LOGICAL,
    CHROME_SUB_LINE_HEIGHT_LOGICAL, ChromeLineSpec, ChromeText, Rect, TextRenderer, Theme,
    WorkspaceLayout,
};
use crate::layout::PaneRect;
use crate::renderer::workbench_icons::WorkbenchIcon;
use crate::renderer::{SidebarCards, banner_appearance};
use daedalus_proto::PaneRole;

mod footer;
mod sidebar;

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
            .filter(|_| !state.zoomed())
            .map_or_else(Vec::new, |workspace| state.terminal_names(workspace));
        for pane_rect in &layout.panes {
            if state.active_workspace_id.is_some() {
                self.build_pane_header_text(pane_rect, state, theme, layout, &split_names);
            }
            self.build_empty_pane_text(state, pane_rect, theme);
            if let Some(footer) = pane_rect.terminal_footer
                && let Some(pane) = state.pane_at(pane_rect.role)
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
                if let Some(item) = self.build_chrome_text_in_family(
                    spec,
                    ChromeText::START,
                    glyphon::Family::Monospace,
                ) {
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
        if let Some(item) = self.build_chrome_text(spec, ChromeText::WRAP) {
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
                state.toast.widget_level.map(|_| WorkbenchIcon::Output)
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
        let Some((title, hint)) = state.terminal_guidance(pane_rect.role) else {
            return;
        };
        let s = self.scale_factor;
        let body = pane_rect.viewport;
        let line = CHROME_LINE_HEIGHT_LOGICAL * s;
        let start = self.chrome_items.len();
        let mut height = 0.;
        let mut width = 0_f32;
        for (text, bold) in [(title, true)]
            .into_iter()
            .chain(hint.map(|hint| (hint, false)))
        {
            let remaining = body.height - height;
            if remaining < line {
                break;
            }
            let spec = ChromeLineSpec {
                text,
                bounds: Rect::new(body.x, body.y + height, body.width, remaining),
                left: body.x,
                top: body.y + height,
                max_w: body.width - 16. * s,
                font_size_logical: if bold {
                    CHROME_FONT_SIZE_LOGICAL
                } else {
                    CHROME_SUB_FONT_SIZE_LOGICAL
                },
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
                color: if bold {
                    theme.text_primary
                } else {
                    theme.text_muted
                },
                bold,
            };
            if let Some(mut item) = self.build_chrome_text(spec, ChromeText::WRAP_TRIMMED) {
                for run in item.buffer.layout_runs() {
                    width = width.max(run.line_w);
                    height += line;
                }
                item.bounds = super::rect_to_bounds(body);
                self.chrome_items.push(item);
            }
        }
        // Center the block as a unit so wrapped recovery steps keep a shared left edge.
        for item in &mut self.chrome_items[start..] {
            item.left += ((body.width - width) * 0.5).round();
            item.top += ((body.height - height) * 0.5).round();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::sidebar_workspace_close_rect;
    use crate::renderer::tests::make_state_with_agent_row;
    use daedalus_proto::{ExternalStatus, StatusLevel};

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
        state.toast.current = Some((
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
    fn empty_pane_centers_guidance_and_wraps_it_in_a_narrow_split() {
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
        let (mut state, mut layout) = make_state_with_agent_row();
        state.set_workspaces(Vec::new());
        let pane = layout
            .panes
            .iter_mut()
            .find(|pane| pane.role == state.focused_role)
            .unwrap();
        for width in [140., 800.] {
            pane.viewport = Rect::new(100., 90., width, 300.);
            renderer.chrome_items.clear();
            renderer.build_empty_pane_text(&state, pane, &Theme::dark());
            let items = &renderer.chrome_items;
            assert_eq!(items.len(), 2);
            assert_eq!(items[0].left, items[1].left);
            let rows = items[1].buffer.layout_runs().count();
            assert_eq!(rows > 1, width < 200.);
            let bottom = items[1].top + rows as f32 * CHROME_LINE_HEIGHT_LOGICAL;
            assert!(
                (items[0].top - pane.viewport.y - (pane.viewport.bottom() - bottom)).abs() <= 1.
            );
            for item in items {
                assert!(item.left > pane.viewport.x);
                assert!(
                    item.buffer
                        .layout_runs()
                        .all(|run| item.left + run.line_w <= pane.viewport.right())
                );
            }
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
    fn an_emptied_workspace_points_at_start_workspace() {
        let (mut state, _) = make_state_with_agent_row();
        let id = state.focused_pane_id().unwrap();
        state.remove_session(id);
        let workspace = state.active_workspace_mut().unwrap();
        workspace.default_panes_pending = Some(false);
        workspace.setup = Some(vec![daedalus_proto::Assignment {
            id: "coding-agent".into(),
            name: "Coding agent".into(),
            role: PaneRole::Agent,
            argv: vec!["claude".into()],
        }]);
        assert_eq!(
            state.terminal_guidance(PaneRole::Agent),
            Some((
                "No terminals open",
                Some("Choose Start workspace to relaunch its saved terminals.")
            ))
        );
        let workspace = state.active_workspace_mut().unwrap();
        workspace.setup = None;
        workspace.stopped = true;
        assert_eq!(
            state.terminal_guidance(PaneRole::Agent),
            Some((
                "Workspace stopped",
                Some("Choose Start workspace to start its terminals again.")
            ))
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
                    images: Vec::new(),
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
            ["Agent terminal · Build passed", "Agent command · exit 0"]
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
            pane_id: None,
            sequence: None,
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
}
