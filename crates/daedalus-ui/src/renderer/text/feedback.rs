use super::{AppState, ChromeLineSpec, Rect, TextLayer, TextRenderer, Theme};
use crate::state::feedback::{Control, DESTINATION, HINT, Layout};

impl TextRenderer {
    pub(super) fn build_feedback_items(
        &mut self,
        state: &AppState,
        theme: &Theme,
        width: f32,
        height: f32,
    ) {
        let Some(draft) = &state.feedback else { return };
        let layout = Layout::new(width, height, self.scale_factor);
        let s = layout.scale;
        let ratio = s / self.scale_factor;
        let editor = layout.editor;
        for (text, y, font, bold) in [
            (draft.title(), 10., 16., true),
            (DESTINATION, 46., 13., false),
            (
                draft.notice.unwrap_or(HINT),
                layout.modal.height / s - 77.,
                12.,
                false,
            ),
        ] {
            let top = layout.modal.y + y * s;
            self.push_modal_line(ChromeLineSpec {
                text,
                top,
                left: editor.x,
                max_w: editor.width,
                bounds: Rect::new(editor.x, top, editor.width, 22. * s),
                font_size_logical: font * ratio,
                line_height_logical: 22. * ratio,
                color: if bold {
                    theme.text_primary
                } else {
                    theme.text_muted
                },
                bold,
            });
        }

        let (position, rows) = draft.visible_rows(&layout);
        if !position.is_empty() {
            let width = layout.buttons[0].1.x - editor.x;
            let top = layout.buttons[0].1.y + 7. * s;
            self.push_modal_line(ChromeLineSpec {
                text: &position,
                top,
                left: editor.x,
                max_w: width,
                bounds: Rect::new(editor.x, top, width, 18. * s),
                font_size_logical: 11. * ratio,
                line_height_logical: 18. * ratio,
                color: theme.text_muted,
                bold: false,
            });
        }
        for (i, (row, current)) in rows.enumerate() {
            let value = &draft.text()[row.clone()];
            self.push_editable_line(
                ChromeLineSpec {
                    text: value,
                    top: editor.y + (6. + i as f32 * 19.) * s,
                    left: editor.x + 8. * s,
                    bounds: editor,
                    max_w: editor.width - 16. * s,
                    font_size_logical: 13. * ratio,
                    line_height_logical: 19. * ratio,
                    color: theme.text_primary,
                    bold: false,
                },
                value,
                draft.selection(),
                row,
                theme,
                TextLayer::Modal {
                    caret_visible: current && draft.focus == Control::Editor,
                },
            );
        }
        for (button, rect) in layout.buttons {
            self.push_modal_button(ChromeLineSpec {
                text: button.label(),
                top: rect.y,
                left: rect.x,
                max_w: rect.width,
                bounds: rect,
                font_size_logical: 13. * ratio,
                line_height_logical: 18. * ratio,
                color: theme.text_primary,
                bold: button == Control::Open,
            });
        }
    }
}
