use super::{ChromeLineSpec, Rect, TextRenderer, Theme};
use crate::settings::{
    Control, OUTPUT_CAPTION_FONT, OUTPUT_CODE_FONT, OUTPUT_INSET, OUTPUT_ROW, OUTPUT_VALUE_FONT,
    OutputRow, SettingsDialog, SettingsLayout, output_caption_width, wrapped_lines,
};

impl TextRenderer {
    pub(super) fn push_output_reading(
        &mut self,
        row: OutputRow<'_>,
        first_line: usize,
        r: Rect,
        theme: &Theme,
        scale: f32,
        dpi: f32,
    ) {
        use glyphon::Family;
        let paint = |renderer: &mut Self, text, rect: Rect, font, color, family| {
            let width = rect.width - 2. * OUTPUT_INSET * scale;
            if first_line > 0
                && first_line
                    >= wrapped_lines(
                        text,
                        width,
                        font * scale,
                        OUTPUT_ROW * scale,
                        family == Family::Monospace,
                    )
            {
                return;
            }
            renderer.push_modal_wrapped_text(
                ChromeLineSpec {
                    text,
                    left: rect.x + OUTPUT_INSET * scale,
                    top: rect.y,
                    max_w: width,
                    bounds: rect,
                    font_size_logical: font * scale / dpi,
                    line_height_logical: OUTPUT_ROW * scale / dpi,
                    color,
                    bold: false,
                },
                family,
                first_line,
            );
        };
        match row {
            OutputRow::Metadata(caption, value) => {
                let width = output_caption_width(r.width, scale);
                paint(
                    self,
                    caption,
                    Rect { width, ..r },
                    OUTPUT_CAPTION_FONT,
                    theme.text_muted,
                    Family::SansSerif,
                );
                paint(
                    self,
                    value,
                    Rect {
                        x: r.x + width,
                        width: r.width - width,
                        ..r
                    },
                    OUTPUT_VALUE_FONT,
                    theme.text_primary,
                    Family::SansSerif,
                );
            }
            OutputRow::Heading(title) => paint(
                self,
                title,
                r,
                OUTPUT_VALUE_FONT,
                theme.text_primary,
                Family::SansSerif,
            ),
            OutputRow::Code(text) => paint(
                self,
                text,
                r,
                OUTPUT_CODE_FONT,
                theme.text_primary,
                Family::Monospace,
            ),
        }
    }

    pub(super) fn push_widget_report_readings(
        &mut self,
        dialog: &SettingsDialog,
        layout: &SettingsLayout,
        theme: &Theme,
        dpi: f32,
    ) {
        let scale = layout.unit;
        for reading in &layout.report_readings {
            let control = reading.control;
            let rect = reading.bounds;
            let (caption, value) = dialog
                .widget_report_readings()
                .nth(match control {
                    Control::CustomDetail(index) => index,
                    _ => unreachable!("only report readings have a reading viewport"),
                })
                .unwrap_or_else(|| (None, std::borrow::Cow::Owned(dialog.label(control))));
            use crate::settings::{REPORT_FONT, REPORT_INSET, REPORT_LINE};
            let mut value_rect = rect;
            if reading.first_line == 0
                && let Some(caption) = caption
            {
                let caption_rect = Rect {
                    height: REPORT_LINE * scale,
                    ..rect
                };
                self.push_modal_line(ChromeLineSpec {
                    text: caption,
                    left: caption_rect.x + REPORT_INSET * scale,
                    top: caption_rect.y,
                    max_w: caption_rect.width - 2. * REPORT_INSET * scale,
                    bounds: caption_rect,
                    font_size_logical: REPORT_FONT * scale / dpi,
                    line_height_logical: REPORT_LINE * scale / dpi,
                    color: theme.text_muted,
                    bold: false,
                });
                value_rect.y += caption_rect.height;
                value_rect.height -= caption_rect.height;
            }
            let first_line = reading
                .first_line
                .saturating_sub(usize::from(caption.is_some()));
            if value_rect.height > 0. {
                self.push_modal_wrapped_text(
                    ChromeLineSpec {
                        text: &value,
                        left: value_rect.x + REPORT_INSET * scale,
                        top: value_rect.y,
                        max_w: value_rect.width - 2. * REPORT_INSET * scale,
                        bounds: value_rect,
                        font_size_logical: REPORT_FONT * scale / dpi,
                        line_height_logical: REPORT_LINE * scale / dpi,
                        color: theme.text_primary,
                        bold: false,
                    },
                    glyphon::Family::SansSerif,
                    first_line,
                );
            }
        }
    }
}
