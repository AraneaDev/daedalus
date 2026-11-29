use super::{AppState, ChromeLineSpec, Rect, TextRenderer, Theme, WorkspaceLayout};
use crate::agent_board::{Appearance, Item, header_button};

impl TextRenderer {
    pub(super) fn build_agent_board_items(
        &mut self,
        state: &AppState,
        layout: &WorkspaceLayout,
        theme: &Theme,
    ) {
        let scale = self.scale_factor;
        if let Some(header) = layout.workspace_header
            && let Some(workspace) = state.active_workspace()
        {
            let button = header_button(header, scale, layout.agent_board.is_some());
            let command = layout.command_palette_button(scale);
            let left = command.map_or(button.rect.x, |rect| rect.x);
            let subtitle = workspace
                .git_branch
                .as_deref()
                .or(state.remote_host.as_deref());
            let title_rect = Rect::new(
                header.x,
                header.y + if subtitle.is_some() { 1. * scale } else { 0. },
                (left - header.x - 6. * scale).max(0.),
                if subtitle.is_some() {
                    header.height * 0.58
                } else {
                    header.height
                },
            );
            let title = Item {
                rect: title_rect,
                label: workspace.name.clone(),
                appearance: Appearance::Section,
                action: None,
            };
            self.board_label(&title, theme);
            if let Some(subtitle) = subtitle {
                self.board_label(
                    &Item {
                        rect: Rect::new(
                            title_rect.x,
                            title_rect.bottom() - 2. * scale,
                            title_rect.width,
                            header.height * 0.40,
                        ),
                        label: subtitle.into(),
                        appearance: Appearance::Muted,
                        action: None,
                    },
                    theme,
                );
            }
            if let Some(command) = command {
                self.push_chrome_button(ChromeLineSpec {
                    text: if command.width >= 101. * scale {
                        if cfg!(target_os = "macos") {
                            "Commands ⌘K"
                        } else {
                            "Commands ^K"
                        }
                    } else {
                        "Commands"
                    },
                    left: command.x + 5. * scale,
                    top: command.y + (command.height - 16. * scale) / 2.,
                    max_w: (command.width - 10. * scale).max(0.),
                    bounds: command,
                    font_size_logical: 11.,
                    line_height_logical: 16.,
                    color: theme.text_primary,
                    bold: false,
                });
            }
            self.board_label(&button, theme);
        }
        if let Some(board) = &layout.agent_board {
            for item in board.items.iter().filter(|item| {
                !item.label.is_empty() && item.rect.bottom() <= board.bounds.bottom()
            }) {
                self.board_label(item, theme);
            }
        }
    }

    fn board_label(&mut self, item: &Item, theme: &Theme) {
        let s = self.scale_factor;
        let (font, fg, bold) = match item.appearance {
            Appearance::Title => (18., theme.text_primary, true),
            Appearance::Section => (14., theme.text_primary, true),
            Appearance::Muted => (12., theme.text_muted, false),
            Appearance::Primary | Appearance::Selected => (13., theme.border_focused, true),
            _ => (13., theme.text_primary, false),
        };
        let line = font * 1.35;
        let padding = 9. * s;
        let spec = ChromeLineSpec {
            text: &item.label,
            left: item.rect.x + padding,
            top: item.rect.y + ((item.rect.height - line * s) / 2.).max(0.),
            max_w: (item.rect.width - padding * 2.).max(1.),
            bounds: item.rect,
            font_size_logical: font,
            line_height_logical: line,
            color: fg,
            bold,
        };
        if item.action.is_some() {
            self.push_chrome_button(spec);
        } else {
            self.push_chrome_line(spec);
        }
    }
}
