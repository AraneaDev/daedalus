use super::{
    AppState, CHROME_BADGE_FONT_SIZE_LOGICAL, CHROME_BADGE_LINE_HEIGHT_LOGICAL,
    CHROME_FONT_SIZE_LOGICAL, CHROME_LINE_HEIGHT_LOGICAL, CHROME_SUB_FONT_SIZE_LOGICAL,
    CHROME_SUB_LINE_HEIGHT_LOGICAL, ChromeLineSpec, ChromeText, Rect, TextRenderer, Theme,
    WorkspaceLayout,
};
use crate::layout::{NamedTab, PaneRect, TerminalTool, session_tabs, tab_label_padding};
use crate::presentation::pane_agent_status_rect;
use crate::renderer::badges::inbox_status_color;
use crate::renderer::workbench_icons::WorkbenchIcon;
use crate::state::PaneViewState;
use crate::theme::Rgba;
use daedalus_proto::{PaneId, PaneRole, PaneStatus};

impl TextRenderer {
    pub(super) fn build_pane_header_text(
        &mut self,
        pane_rect: &PaneRect,
        state: &AppState,
        theme: &Theme,
        layout: &WorkspaceLayout,
        split_names: &[(PaneId, String)],
    ) {
        let s = self.scale_factor;
        let header = pane_rect.header;
        let is_focused = pane_rect.role == state.focused_role;
        let pane_state = state.pane_at(pane_rect.role);
        let title = pane_state
            .filter(|_| pane_rect.terminal_footer.is_none())
            .and_then(|pane| split_pane_details(state, layout, pane_rect, pane))
            .unwrap_or_else(|| pane_title(state, pane_rect, pane_state, split_names));
        let title = pane_state
            .zip(state.active_workspace())
            .and_then(|(pane, ws)| {
                let name = split_names
                    .iter()
                    .find(|(id, _)| *id == pane.summary.id)
                    .map_or_else(
                        || {
                            state
                                .session_name(pane.summary.id)
                                .unwrap_or(pane.summary.role.label())
                        },
                        |(_, name)| name.as_str(),
                    );
                state.format_label(&state.labels.pane, ws, Some(&pane.summary), name)
            })
            .unwrap_or(title);
        let title = match pane_state
            .filter(|_| is_focused)
            .and_then(|pane| crate::agent_board::terminal_context(state, pane.summary.id))
        {
            Some(context) if title.is_empty() => context,
            Some(context)
                if (state.zoomed() || pane_rect.has_split_tabs)
                    && !layout.named_tabs.is_empty() =>
            {
                format!("{context} · {title}")
            }
            Some(context) => format!("{title} · {context}"),
            None => title,
        };
        let preview_selected = is_focused && state.image_preview_selected();
        let agent_status = (!preview_selected)
            .then(|| pane_agent_status(state, pane_rect, pane_state, theme, s))
            .flatten();
        let text_left = self.draw_session_tabs(pane_rect, state, theme, layout);
        let default_right = pane_rect
            .terminal_tools_bounds
            .or(pane_rect.action_pill)
            .map_or(header.right() - 8.0 * s, |pill| pill.x - 8.0 * s);
        let text_right = agent_status.map_or(default_right, |(rect, _, _)| rect.x - 8.0 * s);
        let text_w = (text_right - text_left).max(1.0);
        let title_bounds = Rect::new(text_left, header.y, text_w, header.height);

        if !preview_selected && text_w >= 16. * s {
            self.push_chrome_line(ChromeLineSpec {
                text: &title,
                left: text_left,
                top: header.y + (header.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
                max_w: text_w,
                bounds: title_bounds,
                font_size_logical: CHROME_FONT_SIZE_LOGICAL,
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
                color: if is_focused {
                    theme.text_primary
                } else {
                    theme.text_muted
                },
                bold: false,
            });
        }

        if let Some((rect, label, color)) = agent_status {
            self.draw_agent_status(rect, label, color);
        }
        self.draw_header_action(pane_rect, theme);
        if is_focused {
            for &(tool, rect) in &layout.terminal_tools {
                let icon = match tool {
                    TerminalTool::Find => WorkbenchIcon::Search,
                    TerminalTool::Older => WorkbenchIcon::History,
                    TerminalTool::Live => WorkbenchIcon::LiveOutput,
                    TerminalTool::Actions => WorkbenchIcon::TerminalActions,
                    TerminalTool::TakeSize => WorkbenchIcon::TakeSize,
                };
                let size = 15. * s;
                let color = if state.terminal_tool_enabled(tool) {
                    theme.text_primary
                } else {
                    theme.text_muted.with_alpha(0.55)
                };
                self.workspace_glyph(
                    icon,
                    rect.x + (rect.width - size) / 2.,
                    rect.y + (rect.height - size) / 2.,
                    size,
                    color,
                );
            }
        }
    }

    fn draw_session_tabs(
        &mut self,
        pane_rect: &PaneRect,
        state: &AppState,
        theme: &Theme,
        layout: &WorkspaceLayout,
    ) -> f32 {
        let s = self.scale_factor;
        if (state.zoomed() || pane_rect.has_split_tabs)
            && let Some(last) = layout.named_tabs.last()
        {
            for tab in &layout.named_tabs {
                self.draw_named_tab(tab, state, theme, layout);
            }
            let end = layout
                .preview_tab
                .map_or(last.rect.right(), |tab| tab.rect.right());
            return end + 4. * s;
        }
        if state.zoomed() {
            let tabs = session_tabs(pane_rect, s);
            for (role, rect) in tabs {
                let padding = tab_label_padding(rect, s);
                let label = role.label();
                self.push_chrome_line(ChromeLineSpec {
                    text: label,
                    left: rect.x + padding,
                    top: rect.y + (rect.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
                    max_w: (rect.width - 2. * padding).max(1.),
                    bounds: rect,
                    font_size_logical: CHROME_FONT_SIZE_LOGICAL,
                    line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
                    color: if role == state.focused_role {
                        theme.border_focused
                    } else {
                        theme.text_muted
                    },
                    bold: false,
                });
            }
            tabs[2].1.right() + 4. * s
        } else {
            pane_rect.header.x + 24.0 * s
        }
    }

    fn draw_named_tab(
        &mut self,
        tab: &NamedTab,
        state: &AppState,
        theme: &Theme,
        layout: &WorkspaceLayout,
    ) {
        let s = self.scale_factor;
        let rect = tab.rect;
        let Some(visible) = layout.visible_terminal_tab(tab) else {
            return;
        };
        let session = tab.kind.session();
        let active = !state.image_preview_selected()
            && session.is_some_and(|id| Some(id) == state.focused_pane_id());
        let close = layout.close_tab.filter(|(id, _)| Some(*id) == session);
        if let Some((_, button)) = close {
            let size = 14. * s;
            self.workspace_glyph(
                WorkbenchIcon::Close,
                button.x + (button.width - size) * 0.5,
                button.y + (button.height - size) * 0.5,
                size,
                theme.text_muted,
            );
        }

        let padding = if state.zoomed() {
            tab_label_padding(rect, s)
        } else {
            (7. * s).min(rect.width * 0.12)
        };
        let label_room = rect.width - close.map_or(0., |(_, button)| button.width) - 2. * padding;
        let dot_inset = 16. * s;
        let has_dot_space = if state.zoomed() {
            label_room - dot_inset >= 40. * s
        } else {
            rect.width >= 53. * s
        };
        let pane = session.and_then(|id| state.panes.get(&id));
        let top = rect.y + (rect.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5;
        let mut inset = 0.;
        if let Some(pane) =
            pane.filter(|pane| has_dot_space && pane.summary.role != PaneRole::Agent)
        {
            self.push_chrome_line(ChromeLineSpec {
                text: "●",
                left: rect.x + padding,
                top,
                max_w: 10. * s,
                bounds: visible,
                font_size_logical: 9.,
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
                color: crate::renderer::status_dot_color(pane.summary.status, theme),
                bold: false,
            });
            inset += dot_inset;
        }
        if let Some(pane) = pane.filter(|pane| {
            pane.unread_attention || (pane.summary.role == PaneRole::Agent && label_room >= 32. * s)
        }) {
            if let Some(indicator) = pane.tab_indicator(state.reduced_motion) {
                self.push_chrome_line(ChromeLineSpec {
                    text: &indicator.to_string(),
                    left: rect.x + padding + inset,
                    top,
                    max_w: 14. * s,
                    bounds: visible,
                    font_size_logical: CHROME_FONT_SIZE_LOGICAL,
                    line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
                    color: theme.border_focused,
                    bold: true,
                });
            }
            inset += 18. * s;
        }
        let max_w = (label_room - inset).max(1.);
        let color = if pane.is_some_and(|pane| {
            matches!(pane.summary.status, PaneStatus::Exited { code: Some(code) } if code != 0)
        }) {
            theme.status_err
        } else if active {
            theme.border_focused
        } else {
            theme.text_muted
        };
        self.push_chrome_line(ChromeLineSpec {
            text: &tab.label,
            left: rect.x + inset + padding,
            top,
            max_w,
            bounds: visible,
            font_size_logical: CHROME_FONT_SIZE_LOGICAL,
            line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
            color,
            bold: false,
        });
    }

    fn draw_agent_status(&mut self, rect: Rect, label: &str, color: Rgba) {
        let s = self.scale_factor;
        self.push_chrome_button(ChromeLineSpec {
            text: label,
            left: rect.x + 6.0 * s,
            top: rect.y + (rect.height - CHROME_BADGE_LINE_HEIGHT_LOGICAL * s) * 0.5,
            max_w: (rect.width - 10.0 * s).max(1.0),
            bounds: rect,
            font_size_logical: CHROME_BADGE_FONT_SIZE_LOGICAL,
            line_height_logical: CHROME_BADGE_LINE_HEIGHT_LOGICAL,
            color,
            bold: false,
        });
    }

    fn draw_header_action(&mut self, pane_rect: &PaneRect, theme: &Theme) {
        let s = self.scale_factor;
        let Some(pill) = pane_rect.action_pill else {
            return;
        };
        let (label, icon, color) = match pane_rect.process_role {
            PaneRole::Agent if pill.width < 78. * s => {
                ("Add", WorkbenchIcon::Add, theme.border_focused)
            }
            PaneRole::Agent => ("Add agent", WorkbenchIcon::Add, theme.border_focused),
            PaneRole::Runner if pill.width < 150. * s => {
                ("Forward", WorkbenchIcon::Forward, theme.status_err)
            }
            PaneRole::Runner => (
                if cfg!(target_os = "macos") {
                    "Send Error → Agent ⌘⇧E"
                } else {
                    "Send Error → Agent ^⇧E"
                },
                WorkbenchIcon::Forward,
                theme.status_err,
            ),
            PaneRole::Service => return,
        };
        let icon_size = 12. * s;
        let icon_span = icon_size + 5. * s;
        let max_w = (pill.width - 12. * s - icon_span).max(0.);
        let spec = ChromeLineSpec {
            text: label,
            left: pill.x,
            top: pill.y,
            max_w,
            bounds: pill,
            font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL,
            line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL,
            color,
            bold: false,
        };
        let x = if let Some(mut item) = self.build_chrome_text(spec, ChromeText::CENTERED) {
            item.left += icon_span * 0.5;
            let x = item.left - icon_span;
            self.chrome_items.push(item);
            x
        } else {
            pill.x + (pill.width - icon_size) * 0.5
        };
        self.workspace_glyph(
            icon,
            x,
            pill.y + (pill.height - icon_size) * 0.5,
            icon_size,
            color,
        );
    }
}

pub(super) fn split_pane_details(
    state: &AppState,
    layout: &WorkspaceLayout,
    pane_rect: &PaneRect,
    pane: &PaneViewState,
) -> Option<String> {
    let role = pane_rect.process_role;
    if !pane_rect.has_split_tabs
        || (role == PaneRole::Runner
            && layout.named_tabs.iter().any(|tab| {
                tab.kind.session() == Some(pane.summary.id)
                    && layout.terminal_tab_is_fully_visible(tab)
                    && state.runner_summary_duplicates_tab(pane.summary.id, &tab.label)
            }))
    {
        return None;
    }
    state.widget_label_for(role, Some(pane))
}

fn pane_title(
    state: &AppState,
    pane_rect: &PaneRect,
    pane_state: Option<&PaneViewState>,
    split_names: &[(PaneId, String)],
) -> String {
    let role = pane_rect.process_role;
    let role_label = role.label();

    let cwd_suffix = pane_state
        .and_then(|p| p.summary.cwd.as_ref())
        .and_then(|cwd| cwd.file_name())
        .and_then(|n| n.to_str())
        .map(|name| format!("  {name}"))
        .unwrap_or_default();

    let scroll_suffix = pane_state
        .map(PaneViewState::visible_scroll_distance)
        .filter(|distance| *distance > 0)
        .map(|distance| format!("  [SCROLL -{distance}]"))
        .unwrap_or_default();

    let title = if state.zoomed() || (pane_rect.has_split_tabs && pane_state.is_some()) {
        format!("{cwd_suffix}{scroll_suffix}")
            .trim_start()
            .to_owned()
    } else {
        if pane_state.is_none() && state.panel_preset(pane_rect.role).is_some() {
            return state
                .panel_assignment(pane_rect.role)
                .map_or_else(|| "Missing preset".into(), |a| a.name.clone());
        }
        state.widget_label_for(role, pane_state).unwrap_or_else(|| {
            let label = pane_state
                .and_then(|pane| {
                    split_names
                        .iter()
                        .find(|(id, _)| *id == pane.summary.id)
                        .map(|(_, name)| name.as_str())
                })
                .unwrap_or(role_label);
            format!("{label}{cwd_suffix}{scroll_suffix}")
        })
    };
    match pane_state {
        Some(pane) if !state.zoomed() && !pane_rect.has_split_tabs => {
            crate::state::terminal_title(title, pane.summary.status)
        }
        _ => title,
    }
}

fn pane_agent_status(
    state: &AppState,
    pane_rect: &PaneRect,
    pane_state: Option<&PaneViewState>,
    theme: &Theme,
    scale: f32,
) -> Option<(Rect, &'static str, Rgba)> {
    if state.zoomed() {
        return None;
    }
    use crate::state::inbox::InboxStatus;
    let status = InboxStatus::from_summary(&pane_state?.summary)?;
    let label = status.header_label();
    let color = inbox_status_color(status, theme);
    pane_agent_status_rect(pane_rect, label, scale).map(|rect| (rect, label, color))
}
