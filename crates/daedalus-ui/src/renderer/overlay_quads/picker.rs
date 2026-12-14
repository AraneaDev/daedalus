use super::super::{QuadInstance, push_control};
use super::{OverlayQuads, push_modal_frame, push_picker_selection};
use crate::layout::picker::{action_palette_choices_layout, choice_picker_layout};
use crate::state::ActiveOverlay;

impl OverlayQuads<'_> {
    pub(super) fn picker(&mut self, overlay: ActiveOverlay) {
        let quads = &mut *self.quads;
        let state = self.state;
        let theme = self.theme;
        let screen = self.screen;
        let s = self.s;
        let border_w = self.border_w;
        let (screen_w, screen_h) = screen;
        let global = overlay == ActiveOverlay::ActionPalette && state.action_palette.has_query();
        let (layout, selected) = if overlay == ActiveOverlay::ActionPalette {
            (
                action_palette_choices_layout(screen_w, screen_h, s, state),
                state.action_palette.selected_index,
            )
        } else {
            let selected = state.picker.selected_index;
            (
                choice_picker_layout(
                    screen_w,
                    screen_h,
                    s,
                    state.picker.choice_count(),
                    selected,
                    false,
                ),
                selected,
            )
        };
        push_modal_frame(
            quads,
            layout.modal,
            screen,
            theme,
            border_w,
            layout.divider_height(),
        );
        if global {
            let query = layout.query();
            let scale = layout.unit;
            push_control(
                quads,
                query,
                theme.bg_pane,
                theme.border_unfocused,
                border_w,
                4. * scale,
            );
            if state.action_palette.query_focused {
                let inset = 4. * scale;
                quads.push(QuadInstance::from_xywh(
                    query.x + inset,
                    query.bottom() - border_w,
                    (query.width - 2. * inset).max(0.),
                    border_w,
                    theme.text_muted,
                ));
            }
        }

        if let Some(rect) = layout.choice_rect(selected) {
            push_picker_selection(quads, rect, theme, layout.unit);
        }
    }
}
