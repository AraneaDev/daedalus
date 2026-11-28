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
            let title = if let Some(branch) = &workspace.git_branch {
                format!("{}    /    {}", workspace.name, branch)
            } else {
                workspace.name.clone()
            };
            self.board_label(
                &Item {
                    rect: Rect::new(
                        header.x,
                        header.y,
                        (button.rect.x - 6. * scale).max(0.),
                        header.height,
                    ),
                    label: title,
                    appearance: Appearance::Title,
                    action: None,
                },
                theme,
            );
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
