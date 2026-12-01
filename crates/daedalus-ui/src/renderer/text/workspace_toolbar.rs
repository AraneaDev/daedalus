use super::{AppState, ChromeLineSpec, TextRenderer, Theme, WorkspaceLayout};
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
        let (Some(toolbar), Some(workspace)) =
            (layout.workspace_toolbar(s), state.active_workspace())
        else {
            return;
        };
        let title = toolbar.title;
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
        let subtitle = workspace
            .git_branch
            .as_deref()
            .or(state.remote_host.as_deref());
        let name = ChromeLineSpec {
            text: &workspace.name,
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
        if let Some(item) = self.build_chrome_item(name, false) {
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
                    color: if workspace.git_branch.is_some() {
                        theme.branch_accent.unwrap_or(theme.text_muted)
                    } else {
                        theme.text_muted
                    },
                    ..name
                });
            }
        }

        for (control, rect) in toolbar.controls {
            let (icon, labeled) = match control {
                WorkspaceControl::SearchCommands => (WorkbenchIcon::CommandSearch, false),
                WorkspaceControl::TerminalLayout if state.zoomed => (WorkbenchIcon::Split, false),
                WorkspaceControl::TerminalLayout => (WorkbenchIcon::Focus, false),
                WorkspaceControl::AgentBoard => (WorkbenchIcon::Board, toolbar.board_labeled),
                WorkspaceControl::Theme
                    if state.settings.diagnostics.theme.standard_toggle_target()
                        == ThemeName::DaedalusDark =>
                {
                    (WorkbenchIcon::Moon, false)
                }
                WorkspaceControl::Theme => (WorkbenchIcon::Sun, false),
                WorkspaceControl::Settings => (WorkbenchIcon::Settings, false),
            };
            let size = 17. * s;
            let x = if labeled {
                rect.x + 8. * s
            } else {
                rect.x + (rect.width - size) / 2.
            };
            let ink = if state.hovered_workspace_control == Some(control) {
                theme.border_focused
            } else {
                theme.text_primary
            };
            self.workspace_glyph(icon, x, rect.y + (rect.height - size) / 2., size, ink);
            if labeled {
                let left = x + size + 5. * s;
                self.push_chrome_line(ChromeLineSpec {
                    text: control.label(state),
                    left,
                    top: rect.y + (rect.height - 18. * s) / 2.,
                    max_w: rect.right() - left,
                    bounds: rect,
                    font_size_logical: 12.,
                    line_height_logical: 18.,
                    color: ink,
                    bold: false,
                });
            }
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
