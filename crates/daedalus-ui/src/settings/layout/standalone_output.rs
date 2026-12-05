use super::{
    MARGIN, OUTPUT_HEADER, SCROLL_GUTTER, SettingsLayout, push_reading_viewport, push_row,
    scrollbar_thumb,
};
use crate::{
    geometry::{Rect, modal_header_action},
    settings::{
        Control, SettingsDialog,
        reading_text::{OUTPUT_ROW, output_line_count},
    },
};

const OUTPUT_FOOTER: f32 = 64.;
const OUTPUT_GUIDANCE: f32 = 32.;

impl SettingsDialog {
    fn stacked_runner_footer(&self, width: f32, dpi: f32) -> bool {
        let minimum = if self.runner_assignment.is_some() {
            606.
        } else {
            536.
        };
        width <= minimum * dpi
    }

    pub(super) fn output_footer_height(&self, width: f32, dpi: f32) -> f32 {
        if self.is_runner_output() {
            OUTPUT_FOOTER
                + if self.stacked_runner_footer(width, dpi) {
                    crate::geometry::FIELD_HEIGHT + 8.
                } else {
                    0.
                }
        } else {
            MARGIN
        }
    }

    pub(super) fn output_layout(&self, modal: Rect, dpi: f32) -> SettingsLayout {
        let footer_height = self.output_footer_height(modal.width, dpi);
        let header_height = crate::geometry::modal_header_height(modal, OUTPUT_HEADER, dpi);
        let min_height = 10. + 28. + OUTPUT_GUIDANCE + OUTPUT_ROW + footer_height;
        let unit = dpi
            .min(modal.width / 296.)
            .min((modal.height - header_height) / min_height);
        let inset = MARGIN * unit;
        let width = modal.width - 2. * inset;
        let x = modal.x + inset;
        let title = Rect::new(x, modal.y, width, header_height);
        let section = Rect::new(x, title.bottom() + 10. * unit, width, 28. * unit);
        let footer_top = modal.bottom() - footer_height * unit;
        let pitch = OUTPUT_ROW * unit;
        let content_width = width - SCROLL_GUTTER * unit;
        let rows: Vec<_> = self
            .output_rows()
            .enumerate()
            .flat_map(|(index, row)| {
                (0..output_line_count(row, content_width, unit))
                    .map(move |line| (Control::CustomDetail(index), line))
            })
            .collect();
        let unassisted_rows = (((footer_top - section.bottom()) / pitch).floor() as usize).max(1);
        let needs_guidance = !self.custom.action_output || rows.len() > unassisted_rows;
        let guidance = Rect::new(
            x,
            section.bottom(),
            width,
            if needs_guidance {
                OUTPUT_GUIDANCE * unit
            } else {
                0.
            },
        );
        let top = guidance.bottom();
        let visible = (((footer_top - top) / pitch).floor() as usize).max(1);
        let max_first_row = rows.len().saturating_sub(visible);
        let first_row = self.first_row.min(max_first_row);
        let mut controls = Vec::new();
        let mut output_readings = Vec::new();
        for (index, &(control, line)) in rows.iter().skip(first_row).take(visible).enumerate() {
            push_reading_viewport(
                &mut output_readings,
                &mut controls,
                control,
                Rect::new(x, top + index as f32 * pitch, content_width, pitch),
                line,
            );
        }
        let runner = self.is_runner_output();
        if runner {
            let first_action = controls.len();
            let (actions, actions_width): (&[Control], f32) = if self.runner_assignment.is_some() {
                (
                    &[
                        Control::Cancel,
                        Control::RerunOutput,
                        Control::ForwardOutput,
                    ],
                    250.,
                )
            } else {
                (&[Control::Cancel, Control::ForwardOutput], 186.)
            };
            let actions_width = width.min(actions_width * unit);
            push_row(
                &mut controls,
                actions,
                x + width - actions_width,
                modal.bottom() - 46. * unit,
                actions_width,
                unit,
            );
            for (_, rect) in &mut controls[first_action..] {
                *rect = crate::geometry::button_in(*rect, unit);
            }
            let close = controls[first_action].1;
            let gap = 8. * unit;
            let height = crate::geometry::FIELD_HEIGHT * unit;
            let (field_x, field_y, field_width) = if self.stacked_runner_footer(modal.width, dpi) {
                (x, close.y - gap - height, width)
            } else {
                let field_width = (270. * unit).min((close.x - x - gap).max(0.));
                (
                    close.x - gap - field_width,
                    close.bottom() - height,
                    field_width,
                )
            };
            controls.insert(
                first_action + 1,
                (
                    Control::RunnerRecipient,
                    Rect::new(field_x, field_y, field_width, height),
                ),
            );
        } else {
            controls.push((
                Control::Cancel,
                modal_header_action(
                    Rect {
                        height: title.height,
                        ..modal
                    },
                    dpi,
                ),
            ));
        }
        let scrollbar = (max_first_row > 0).then(|| {
            let track = Rect::new(x + width - 3. * unit, top, 3. * unit, footer_top - top);
            let thumb = scrollbar_thumb(
                track,
                unit,
                visible as f32 / rows.len() as f32,
                first_row as f32 / max_first_row as f32,
            );
            (track, thumb)
        });
        SettingsLayout {
            modal,
            unit,
            title,
            section,
            guidance,
            navigation: section,
            hint: Rect::new(x, footer_top, width, if runner { 18. * unit } else { 0. }),
            rail: None,
            preview: None,
            live_widget_preview: None,
            report_readings: Vec::new(),
            output_readings,
            scrollbar,
            controls,
            field_captions: Vec::new(),
            pane_widget_groups: Vec::new(),
            widget_appearance_groups: Vec::new(),
            element_cards: Vec::new(),
            first_row,
            max_first_row,
            end_row: (first_row + visible).min(rows.len()),
            partial_json_field: None,
            scroll_offsets: None,
            last_report_row: None,
        }
    }
}
