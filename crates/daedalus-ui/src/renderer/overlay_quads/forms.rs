use super::super::{QuadInstance, Rect, push_control, push_focus_underline, selection_background};
use super::{OverlayQuads, push_modal_frame, push_picker_selection};
use crate::layout::overlays::{close_modal_metrics, modal_choice_box};
use crate::layout::picker::choice_picker_layout;

impl OverlayQuads<'_> {
    pub(super) fn failure_recipients(&mut self, choices: &crate::state::FailureRecipients) {
        let quads = &mut *self.quads;
        let theme = self.theme;
        let screen = self.screen;
        let s = self.s;
        let border_w = self.border_w;
        let (screen_w, screen_h) = screen;
        let layout = choice_picker_layout(
            screen_w,
            screen_h,
            s,
            choices.agents.len(),
            choices.selected,
            false,
        );
        push_modal_frame(
            quads,
            layout.modal,
            screen,
            theme,
            border_w,
            layout.divider_height(),
        );
        if layout.visible.contains(&choices.selected) {
            push_picker_selection(
                quads,
                layout.row(choices.selected - layout.visible.start),
                theme,
                layout.unit,
            );
        }
    }

    pub(super) fn setup_review(&mut self) {
        let quads = &mut *self.quads;
        let state = self.state;
        let theme = self.theme;
        let screen = self.screen;
        let s = self.s;
        let border_w = self.border_w;
        let (screen_w, screen_h) = screen;
        let modal = crate::setup_review::modal_rect(screen_w, screen_h, s);
        let review = &state.setup_review;
        let layout = review.layout(modal, s);
        push_modal_frame(quads, modal, screen, theme, border_w, layout.header.height);
        for &(control, rect) in &layout.controls {
            let Some(visible) = layout.visible_control(control, rect) else {
                continue;
            };
            use crate::setup_review::Control;
            if control == Control::Tool && !review.busy && !review.enabled(control) {
                continue;
            }
            if let Control::Launch(index) = control {
                let square = modal_choice_box(rect, layout.body_unit);
                if let Some(square) = square.intersection(visible) {
                    let accent = if review.enabled(control) {
                        theme.border_focused
                    } else {
                        theme.text_muted
                    };
                    let (fill, edge) = if review.starts_on_open(index) {
                        (accent, accent)
                    } else {
                        (theme.bg_pane, theme.border_unfocused)
                    };
                    push_control(quads, square, fill, edge, border_w, 3. * layout.body_unit);
                }
                if review.focus == control && rect.bottom() <= layout.body.bottom() {
                    push_focus_underline(quads, visible, layout.unit, theme.text_muted);
                }
                continue;
            }
            let primary = control == Control::Open && review.enabled(control);
            let fill = if primary {
                selection_background(theme)
            } else if matches!(control, Control::Command(_)) {
                theme.bg_pane
            } else {
                theme.bg_header
            };
            push_control(
                quads,
                visible,
                fill,
                theme.border_unfocused,
                border_w,
                4.0 * s,
            );
            if review.focus == control
                && (!control.in_body() || rect.bottom() <= layout.body.bottom())
            {
                push_focus_underline(quads, visible, layout.unit, theme.text_muted);
            }
        }
        let footer_border = Rect::new(
            layout.footer.x,
            layout.footer.y - 4. * layout.unit,
            layout.footer.width,
            border_w,
        );
        quads.push(QuadInstance::new(footer_border, theme.border_unfocused));
        if let Some((track, thumb)) = layout.scrollbar {
            super::super::paint_scrollbar(quads, track, thumb, theme, layout.unit);
        }
    }

    pub(super) fn workspace_form(&mut self) {
        let quads = &mut *self.quads;
        let state = self.state;
        let theme = self.theme;
        let screen = self.screen;
        let s = self.s;
        let border_w = self.border_w;
        let (screen_w, screen_h) = screen;
        let form = &state.workspace_form;
        let modal = form.modal_rect(screen_w, screen_h, s);
        let heading = form.title_rect(modal).height;
        push_modal_frame(quads, modal, screen, theme, border_w, heading);
        for (control, rect) in form.controls(modal) {
            use crate::workspace_form::Control as Field;
            let primary = control == Field::Save && form.enabled(control);
            let focused = form.focus == control && form.enabled(control);
            let fill = if primary {
                selection_background(theme)
            } else if matches!(control, Field::Name | Field::Folder) {
                theme.bg_pane
            } else {
                theme.bg_header
            };
            push_control(quads, rect, fill, theme.border_unfocused, border_w, 4.0 * s);
            if focused {
                push_focus_underline(quads, rect, s, theme.text_muted);
            }
        }
        if let Some((track, thumb)) = form.recent_scrollbar(modal) {
            super::super::paint_scrollbar(quads, track, thumb, theme, s);
        }
    }

    pub(super) fn prompt_panel(&mut self, notes: bool) {
        let (modal, [decline, approve]) =
            crate::layout::overlays::confirmation_rects(self.screen.0, self.screen.1, self.s);
        let metrics = close_modal_metrics(modal, self.s);
        push_modal_frame(
            self.quads,
            modal,
            self.screen,
            self.theme,
            self.border_w,
            metrics.header(modal).height,
        );
        if !notes {
            push_control(
                self.quads,
                decline,
                self.theme.bg_header,
                self.theme.border_unfocused,
                self.border_w,
                4.0 * metrics.scale,
            );
        }
        self.quads.push(
            QuadInstance::new(approve, selection_background(self.theme)).rounded(
                4.0 * metrics.scale,
                0.,
                0.,
            ),
        );
        let focused = if notes || self.state.local_prompt.approve_focused {
            approve
        } else {
            decline
        };
        push_focus_underline(self.quads, focused, metrics.scale, self.theme.text_muted);
    }
}
