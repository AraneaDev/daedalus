use super::{AppState, ChromeLineSpec, ChromeText, Rect, TextRenderer, Theme, WorkspaceLayout};
use crate::layout::WorkspaceControl;
use crate::renderer::workbench_icons::WorkbenchIcon;
use crate::theme::{Rgba, ThemeName};

impl TextRenderer {
    pub(super) fn build_workspace_toolbar(
        &mut self,
        state: &AppState,
        layout: &WorkspaceLayout,
        theme: &Theme,
    ) {
        let s = self.scale_factor;
        let Some(header) = layout.workspace_header else {
            return;
        };
        for tab in &layout.task_tabs {
            self.push_chrome_line(ChromeLineSpec {
                text: &tab.label,
                left: tab.rect.x + 10. * s,
                top: tab.rect.y + (tab.rect.height - 18. * s) / 2.,
                max_w: (tab.rect.width - 20. * s).max(0.),
                bounds: tab.rect,
                font_size_logical: 13.,
                line_height_logical: 18.,
                color: if tab.selected {
                    theme.text_primary
                } else {
                    theme.text_muted
                },
                bold: tab.selected,
            });
        }
        let toolbar = layout.workspace_toolbar(s);
        let workspace = state.active_workspace();
        let title = toolbar.as_ref().map_or(
            Rect::new(
                10. * s,
                header.y,
                (header.width - 20. * s).max(0.),
                header.height,
            ),
            |toolbar| toolbar.title,
        );
        if title.width >= 32. * s {
            self.workspace_glyph(
                WorkbenchIcon::Mark,
                title.x,
                title.y + (title.height - 26. * s) / 2.,
                26. * s,
                theme.text_primary,
            );
        }
        let name_left = title.x + 34. * s;
        let label_width = (title.right() - name_left).max(0.);
        let branch = workspace.and_then(|workspace| workspace.git_branch.as_deref());
        let subtitle = branch.or(state.remote_host.as_deref());
        let title_text = workspace.map(|ws| state.workspace_title(ws));
        let name = ChromeLineSpec {
            text: title_text.as_deref().unwrap_or("Daedalus"),
            left: name_left,
            top: title.y + (title.height - 19. * s) / 2.,
            max_w: if subtitle.is_some() && label_width > 130. * s {
                label_width * 0.62
            } else {
                label_width
            },
            bounds: title,
            font_size_logical: 14.,
            line_height_logical: 19.,
            color: theme.text_primary,
            bold: false,
        };
        if let Some(item) = self.build_chrome_text(name, ChromeText::START) {
            let name_end = name_left
                + item
                    .buffer
                    .layout_runs()
                    .next()
                    .map_or(0., |run| run.line_w);
            self.chrome_items.push(item);
            let branch_left = name_end + 12. * s;
            if let Some(subtitle) = subtitle
                && title.right() - branch_left >= 52. * s
            {
                self.push_chrome_line(ChromeLineSpec {
                    text: subtitle,
                    left: branch_left,
                    max_w: title.right() - branch_left,
                    font_size_logical: 12.,
                    color: if branch.is_some() {
                        theme.branch_accent.unwrap_or(theme.text_muted)
                    } else {
                        theme.text_muted
                    },
                    ..name
                });
            }
        }

        let Some(toolbar) = toolbar else { return };
        for (control, rect) in toolbar.controls {
            let ink = if control.is_selected_view(layout.agent_board.is_some())
                || state.hover.workspace_control == Some(control)
            {
                theme.border_focused
            } else {
                theme.text_primary
            };
            if control.is_view_tab() && toolbar.tabs_labeled {
                self.push_chrome_button(ChromeLineSpec {
                    text: control.label(state),
                    left: rect.x,
                    top: rect.y + (rect.height - 18. * s) / 2.,
                    max_w: rect.width,
                    bounds: rect,
                    font_size_logical: 12.,
                    line_height_logical: 18.,
                    color: ink,
                    bold: false,
                });
                continue;
            }
            let icon = match control {
                WorkspaceControl::Terminals => WorkbenchIcon::TerminalActions,
                WorkspaceControl::AgentBoard => WorkbenchIcon::Board,
                WorkspaceControl::SearchCommands => WorkbenchIcon::CommandSearch,
                WorkspaceControl::TerminalLayout if state.zoomed() => WorkbenchIcon::Split,
                WorkspaceControl::TerminalLayout => WorkbenchIcon::Focus,
                WorkspaceControl::Theme
                    if state.theme().standard_toggle_target() == ThemeName::DaedalusDark =>
                {
                    WorkbenchIcon::Moon
                }
                WorkspaceControl::Theme => WorkbenchIcon::Sun,
                WorkspaceControl::Settings => WorkbenchIcon::Settings,
            };
            let size = 17. * s;
            let x = rect.x + (rect.width - size) / 2.;
            self.workspace_glyph(icon, x, rect.y + (rect.height - size) / 2., size, ink);
        }
    }

    pub(super) fn workspace_glyph(
        &mut self,
        icon: WorkbenchIcon,
        left: f32,
        top: f32,
        size: f32,
        color: Rgba,
    ) {
        self.toolbar_glyphs.push(glyphon::CustomGlyph {
            id: icon as u16,
            left,
            top,
            width: size.round(),
            height: size.round(),
            color: Some(color.to_glyphon_color()),
            snap_to_physical_pixel: true,
            metadata: 0,
        });
    }
}
