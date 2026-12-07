use super::super::{
    QuadInstance, Rect, Rgba, push_control, push_focus_underline, selection_background,
};
use super::{OverlayQuads, push_modal_frame};
use crate::layout::overlays::modal_choice_box;
use crate::settings::{Control, OutputRow};

impl OverlayQuads<'_> {
    pub(super) fn settings(&mut self) {
        let state = self.state;
        let theme = self.theme;
        let screen = self.screen;
        let s = self.s;
        let border_w = self.border_w;
        let quads = &mut *self.quads;
        let (screen_w, screen_h) = screen;
        let modal = state.settings.modal_rect(screen_w, screen_h, s);
        let layout = state.settings.layout(modal, s);
        let unit = layout.unit;
        push_modal_frame(quads, modal, screen, theme, border_w, layout.title.height);
        if let Some(level) = state.settings.widget_output_level() {
            let size = 8. * unit;
            let color = match level {
                daedalus_proto::StatusLevel::Info => theme.text_muted,
                _ => super::super::external_status_color(level, theme),
            };
            let dot = Rect::new(
                layout.section.x + 11. * unit,
                layout.section.y + (layout.section.height - size) / 2.,
                size,
                size,
            );
            quads.push(QuadInstance::new(dot, color).rounded(size / 2., 0., 0.));
        }
        if let Some(rail) = layout.rail {
            quads.push(
                QuadInstance::new(rail, theme.bg_pane.with_alpha(0.83)).rounded(8. * unit, 0., 0.),
            );
            quads.push(QuadInstance::new(rail, theme.border_unfocused).rounded(
                8. * unit,
                border_w,
                0.,
            ));
        }
        if layout.hint.height > 0. || state.settings.widget_editor_page().is_some() {
            quads.push(QuadInstance::new(
                Rect::new(layout.hint.x, layout.hint.y, layout.hint.width, border_w),
                theme.border_unfocused,
            ));
        }
        if let Some((track, thumb)) = layout.scrollbar {
            super::super::paint_scrollbar(quads, track, thumb, theme, unit);
        }
        for &(_, card) in &layout.element_cards {
            push_control(
                quads,
                card,
                theme.bg_header,
                theme.border_unfocused,
                border_w,
                5. * unit,
            );
        }
        if let Some(preview) = layout.preview
            && let Some(sample) = state.settings.appearance_sample(preview, unit)
        {
            push_control(
                quads,
                preview,
                theme.bg_pane,
                theme.border_unfocused,
                border_w,
                5. * unit,
            );
            super::super::footer_widget::FooterWidget::appearance_sample(
                &sample.name,
                &sample.display,
                &sample.result,
            )
            .paint(quads, sample.bounds, None, theme, unit);
        }
        if let Some(preview) = &layout.live_widget_preview
            && let Some((name, definition, result)) = state.settings.custom.tested_widget_sample()
        {
            super::super::footer_widget::FooterWidget::from_definition(
                name,
                Some(definition),
                Some(result),
            )
            .paint_rows(quads, preview.bounds, &preview.rows, theme, unit);
        }
        let mut output_well: Option<Rect> = None;
        for (control, rect) in layout.controls {
            if control == Control::CustomDetail(0) && layout.live_widget_preview.is_some() {
                continue;
            }
            if let Some(checked) = state.settings.checkbox_checked(control) {
                self.settings_checkbox(control, rect, checked, unit);
                continue;
            }
            let output_row = match control {
                Control::CustomDetail(index) => state.settings.output_row(index),
                _ => None,
            };
            if matches!(output_row, Some(OutputRow::Code(_))) {
                let top = output_well.map_or(rect.y, |well| well.y);
                output_well = Some(Rect::new(rect.x, top, rect.width, rect.bottom() - top));
                continue;
            }
            if let Some(well) = output_well.take() {
                self.flush_output_well(well, layout.guidance.bottom(), layout.hint.y, unit);
            }
            if output_row.is_some() || matches!(control, Control::PresetLaunchFailure(_)) {
                continue;
            }
            if control == Control::CloseSettings
                || (control == Control::Cancel && state.settings.is_standalone_output())
            {
                self.settings_close_underline(control, rect, unit);
                continue;
            }
            let widget_choice = matches!(
                control,
                Control::SelectWidget(_) | Control::SelectTemplate(_)
            );
            if control.is_settings_navigation() || widget_choice {
                self.settings_navigation_control(
                    control,
                    rect,
                    widget_choice,
                    layout.rail.is_none(),
                    unit,
                );
                continue;
            }
            if matches!(control, Control::DiagnosticHeading(_))
                || control.status_heading().is_some()
            {
                continue;
            }
            if state.settings.is_widget_report_text(control) {
                continue;
            }
            if state.settings.is_read_only_text(control) {
                if control.element_base() == Control::CustomElementPosition {
                    continue;
                }
                let inset = 11.0 * unit;
                self.quads.push(QuadInstance::from_xywh(
                    rect.x + inset,
                    rect.bottom() - border_w,
                    (rect.width - 2.0 * inset).max(0.0),
                    border_w,
                    theme.border_unfocused,
                ));
                continue;
            }
            self.settings_button(control, rect, unit);
        }
    }

    fn settings_checkbox(&mut self, control: Control, rect: Rect, checked: bool, unit: f32) {
        let quads = &mut *self.quads;
        let state = self.state;
        let theme = self.theme;
        let border_w = self.border_w;
        if control == Control::CustomPin {
            push_control(
                quads,
                rect,
                theme.bg_header,
                theme.border_unfocused,
                border_w,
                4. * unit,
            );
        }
        let mut square = modal_choice_box(rect, unit);
        if control == Control::CustomPin {
            square.x += 9. * unit;
        }
        let (fill, edge) = if checked {
            let accent = if state.settings.enabled(control) {
                theme.border_focused
            } else {
                theme.text_muted
            };
            (accent, accent)
        } else {
            (theme.bg_pane, theme.border_unfocused)
        };
        push_control(quads, square, fill, edge, border_w, 3. * unit);
        if state.settings.focus == control {
            push_focus_underline(quads, rect, unit, theme.text_muted);
        }
    }

    fn flush_output_well(&mut self, well: Rect, guidance_bottom: f32, hint_y: f32, unit: f32) {
        let top = (well.y - 2. * unit).max(guidance_bottom);
        let bottom = (well.bottom() + 2. * unit).min(hint_y);
        push_control(
            self.quads,
            Rect {
                y: top,
                height: bottom - top,
                ..well
            },
            self.theme.bg_pane,
            self.theme.border_unfocused,
            self.border_w,
            4. * unit,
        );
    }

    fn settings_close_underline(&mut self, control: Control, rect: Rect, unit: f32) {
        let state = self.state;
        let s = self.s;
        if state.settings.focus == control {
            let scale = if state.settings.is_runner_output() {
                unit
            } else {
                s
            };
            let underline = Rect::new(
                rect.x + (rect.width - 10. * scale) * 0.5,
                rect.y + rect.height * 0.5 + 9. * scale,
                10. * scale,
                scale,
            );
            self.quads
                .push(QuadInstance::new(underline, self.theme.text_primary));
        }
    }

    fn settings_navigation_control(
        &mut self,
        control: Control,
        rect: Rect,
        widget_choice: bool,
        no_rail: bool,
        unit: f32,
    ) {
        let quads = &mut *self.quads;
        let state = self.state;
        let theme = self.theme;
        let border_w = self.border_w;
        let selected = state.settings.page_selected(control);
        let focused = state.settings.focus == control
            && (widget_choice || state.settings.navigation_focus_visible);
        let fill = if selected {
            selection_background(theme)
        } else if widget_choice {
            theme.bg_pane
        } else if focused {
            theme.bg_header
        } else {
            Rgba::new(0., 0., 0., 0.)
        };
        let border = if selected && no_rail && !widget_choice {
            theme.border_unfocused
        } else {
            Rgba::new(0., 0., 0., 0.)
        };
        push_control(quads, rect, fill, border, border_w, 6. * unit);
        if focused && widget_choice {
            push_focus_underline(quads, rect, unit, theme.text_muted);
        } else if focused {
            quads.push(QuadInstance::from_xywh(
                rect.x + 10. * unit,
                rect.bottom() - 4. * unit,
                12. * unit,
                border_w,
                theme.text_muted,
            ));
        }
        if selected {
            let marker = Rect::new(rect.x, rect.y + unit, 2. * unit, rect.height - 2. * unit);
            quads.push(QuadInstance::new(marker, theme.border_focused).rounded(unit, 0., 0.));
        }
    }

    fn settings_button(&mut self, control: Control, rect: Rect, unit: f32) {
        let quads = &mut *self.quads;
        let state = self.state;
        let theme = self.theme;
        let s = self.s;
        let border_w = self.border_w;
        let primary = control.primary()
            && state.settings.enabled(control)
            && !state.settings_widget_action_pending(control);
        let appearance_choice = control.widget_appearance_group().is_some();
        let selected = state.settings.page_selected(control);
        let border = if appearance_choice && selected {
            theme.border_focused
        } else if primary {
            theme.border_focused.with_alpha(0.42)
        } else {
            theme.border_unfocused.with_alpha(0.7)
        };
        let fill = if primary || selected {
            selection_background(theme)
        } else if control.field_label().is_some() {
            theme.bg_pane
        } else {
            theme.bg_header.with_alpha(0.6)
        };
        push_control(
            quads,
            rect,
            fill,
            border,
            border_w,
            if appearance_choice { 4. * unit } else { 6. * s },
        );
        if state.settings.focus == control {
            let focus_color = if state.settings.widget_exit_prompt().is_some() {
                theme.border_focused
            } else {
                theme.text_muted
            };
            push_focus_underline(quads, rect, unit, focus_color);
        }
    }
}
