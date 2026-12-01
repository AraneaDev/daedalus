use super::{
    AppState, CHROME_FONT_SIZE_LOGICAL, CHROME_SUB_FONT_SIZE_LOGICAL, ChromeLineSpec, Rect,
    TextRenderer, Theme,
};
use crate::renderer::workbench_icons::WorkbenchIcon;
use crate::settings::{Control, OutputRow};

impl TextRenderer {
    pub(super) fn build_settings_items(&mut self, state: &AppState, theme: &Theme, w: f32, h: f32) {
        let dpi = self.scale_factor;
        let modal = state.settings.modal_rect(w, h, dpi);
        let dialog = &state.settings;
        let layout = dialog.layout(modal, dpi);
        let scale = layout.unit;
        let widget_editor = dialog.widget_editor_page().is_some();
        let title = if widget_editor {
            Rect {
                x: layout.title.x - 16. * scale,
                width: layout.title.width + 16. * scale,
                ..layout.title
            }
        } else {
            layout.title
        };
        let title_icon = Rect::new(title.x + 11.0 * scale, title.y, 14.0 * scale, title.height);
        if !dialog.is_standalone_output() {
            self.modal_icon(
                WorkbenchIcon::Settings,
                title_icon,
                14.0 * scale,
                theme.text_primary,
            );
        }
        let title_indent = if dialog.is_standalone_output() {
            0.
        } else {
            21. * scale
        };
        let glyph_width =
            self.cell_w * (CHROME_FONT_SIZE_LOGICAL * scale) / (self.font_size_logical * dpi);
        let mut line = |text: &str, rect: Rect, size: f32, color, bold, centered| {
            let inset = 11.0 * scale;
            let spec = ChromeLineSpec {
                text,
                left: rect.x + inset,
                top: rect.y + (rect.height - size * 1.4 * scale) * 0.5,
                max_w: (rect.width - 2.0 * inset).max(1.0),
                bounds: rect,
                font_size_logical: size * scale / dpi,
                line_height_logical: size * 1.4 * scale / dpi,
                color,
                bold,
            };
            if centered {
                self.push_modal_button(spec);
            } else {
                self.push_modal_line(spec);
            }
        };
        line(
            dialog.dialog_title(),
            Rect {
                x: title.x + title_indent,
                width: (title.width - title_indent).max(0.0),
                ..title
            },
            super::MODAL_TITLE_FONT_SIZE_LOGICAL,
            theme.text_primary,
            false,
            false,
        );
        let section = layout.section;
        let position = dialog.position_label();
        let count_width = if position.is_empty() {
            0.
        } else {
            (105.0 * scale).min(section.width * 0.30)
        };
        line(
            &dialog.heading(),
            Rect {
                width: section.width - count_width,
                ..section
            },
            super::MODAL_TITLE_FONT_SIZE_LOGICAL,
            theme.text_primary,
            false,
            false,
        );
        if !position.is_empty() {
            line(
                &position,
                Rect {
                    x: section.right() - count_width,
                    width: count_width,
                    ..section
                },
                CHROME_SUB_FONT_SIZE_LOGICAL,
                theme.text_muted,
                false,
                true,
            );
        }
        let line_height = layout.guidance.height * 0.5;
        for (index, message) in dialog.guidance().into_iter().enumerate() {
            line(
                message,
                Rect {
                    y: layout.guidance.y + index as f32 * line_height,
                    height: line_height,
                    ..layout.guidance
                },
                CHROME_SUB_FONT_SIZE_LOGICAL,
                theme.text_muted,
                false,
                false,
            );
        }
        if let Some(sample) = layout
            .preview
            .and_then(|preview| dialog.appearance_sample(preview, scale))
        {
            line(
                "Appearance preview",
                sample.label,
                CHROME_SUB_FONT_SIZE_LOGICAL,
                theme.text_muted,
                false,
                false,
            );
            let widget = crate::renderer::footer_widget::FooterWidget::appearance_sample(
                &sample.result.label,
                &sample.display,
                &sample.result,
            );
            let dot_inset = if widget.shows_status_light() {
                15. * scale
            } else {
                0.
            };
            let text_rect = Rect {
                x: sample.bounds.x + dot_inset,
                width: sample.bounds.width - dot_inset,
                ..sample.bounds
            };
            let title = widget.title();
            line(
                &title,
                text_rect,
                CHROME_SUB_FONT_SIZE_LOGICAL,
                widget.text_color(theme),
                false,
                !widget.shows_status_light(),
            );
        }
        for &(c, r) in &layout.controls {
            if let Control::CustomDetail(index) = c
                && let Some(row) = dialog.output_row(index)
            {
                match row {
                    OutputRow::Metadata(caption, value) => {
                        let width = (152. * scale).min(r.width * 0.42);
                        line(
                            caption,
                            Rect { width, ..r },
                            CHROME_SUB_FONT_SIZE_LOGICAL,
                            theme.text_muted,
                            false,
                            false,
                        );
                        line(
                            value,
                            Rect {
                                x: r.x + width,
                                width: r.width - width,
                                ..r
                            },
                            CHROME_FONT_SIZE_LOGICAL,
                            theme.text_primary,
                            false,
                            false,
                        );
                    }
                    OutputRow::Heading(title) => line(
                        title,
                        r,
                        CHROME_FONT_SIZE_LOGICAL,
                        theme.text_primary,
                        true,
                        false,
                    ),
                    OutputRow::Code(text) => line(
                        text,
                        r,
                        CHROME_SUB_FONT_SIZE_LOGICAL,
                        theme.text_primary,
                        false,
                        false,
                    ),
                }
                continue;
            }
            let active = dialog.focus == c || dialog.page_selected(c);
            if c.is_settings_navigation() {
                let in_rail = layout.rail.is_some();
                let dispatch = in_rail && c == crate::settings::Control::AgentDispatch;
                let label_rect = if dispatch {
                    Rect {
                        width: r.width - 24. * scale,
                        ..r
                    }
                } else {
                    r
                };
                line(
                    &dialog.label(c),
                    label_rect,
                    CHROME_FONT_SIZE_LOGICAL,
                    if !dialog.enabled(c) {
                        theme.text_muted
                    } else if dialog.page_selected(c) {
                        theme.border_focused
                    } else {
                        theme.text_primary
                    },
                    false,
                    !in_rail,
                );
                if dispatch {
                    line(
                        "›",
                        Rect {
                            x: label_rect.right(),
                            width: 24. * scale,
                            ..r
                        },
                        CHROME_FONT_SIZE_LOGICAL,
                        theme.text_muted,
                        false,
                        true,
                    );
                }
                continue;
            }

            if let Some(caption) = c
                .field_label()
                .or_else(|| (c == crate::settings::Control::Role).then(|| "Pane".to_owned()))
            {
                let caption_width = if dialog.is_custom_page() {
                    // Line up the editor's values even when neighboring captions differ in length.
                    // The standalone import path and JSON field carry longer descriptions.
                    let width = match c {
                        crate::settings::Control::CustomRoot
                        | crate::settings::Control::CustomDefinition => {
                            caption.chars().count() as f32 * 8.0 + 24.0
                        }
                        _ => 160.0,
                    };
                    (width * scale).min(r.width * 0.68)
                } else {
                    (100.0 * scale).min(r.width * 0.38)
                };
                let value = Rect::new(r.x + caption_width, r.y, r.width - caption_width, r.height);
                let columns = ((value.width - 22.0 * scale) / glyph_width).max(1.0) as usize;
                let display = dialog.visible_label(c, columns + caption.len() + 3);
                let value_text = display
                    .strip_prefix(&format!("{caption}   "))
                    .unwrap_or(&display);
                line(
                    &caption,
                    Rect::new(r.x, r.y, caption_width, r.height),
                    CHROME_SUB_FONT_SIZE_LOGICAL,
                    theme.text_muted,
                    false,
                    false,
                );
                line(
                    value_text,
                    value,
                    CHROME_FONT_SIZE_LOGICAL,
                    theme.text_primary,
                    false,
                    false,
                );
                continue;
            }
            let mut label = dialog.label(c);
            if widget_editor && r.width < 150. * scale {
                use crate::settings::Control::*;
                label = match c {
                    CustomBack if r.width < 140. * scale => "Back".into(),
                    CustomPreview if r.width < 115. * scale => "Preview".into(),
                    CustomSave if r.width < 105. * scale => "Save".into(),
                    CustomDiscardDefinition if r.width < 115. * scale => "Discard".into(),
                    CustomDiscardDefinition => "Discard JSON".into(),
                    CustomApplyDefinition if r.width < 115. * scale => "Apply".into(),
                    CustomApplyDefinition => "Apply draft".into(),
                    _ => label,
                };
            }
            if matches!(
                c,
                crate::settings::Control::ServiceWidget | crate::settings::Control::RunnerWidget
            ) && r.width < 170. * scale
                && label.starts_with("Remove ")
            {
                // The adjacent preset identifies the role on narrow layouts.
                // AccessKit still exposes the full label.
                label = "Remove".into();
            }
            let read_only = dialog.is_read_only_text(c);
            let enabled = dialog.enabled(c);
            let color = if read_only {
                theme.text_primary
            } else if !enabled {
                theme.text_muted
            } else if c.primary() || active {
                theme.border_focused
            } else {
                theme.text_primary
            };
            line(
                &label,
                r,
                if read_only {
                    CHROME_FONT_SIZE_LOGICAL
                } else {
                    super::MODAL_BUTTON_FONT_SIZE_LOGICAL
                },
                color,
                false,
                !read_only,
            );
        }
        let hint = if dialog.is_standalone_output() {
            dialog.error.as_deref().unwrap_or_default()
        } else {
            dialog.hint()
        };
        if !hint.is_empty() {
            line(
                hint,
                layout.hint,
                CHROME_SUB_FONT_SIZE_LOGICAL,
                if dialog.error.is_some() {
                    theme.status_err
                } else {
                    theme.text_muted
                },
                false,
                false,
            );
        }
    }
}
