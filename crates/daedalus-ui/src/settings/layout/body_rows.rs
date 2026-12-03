use super::{
    APPEARANCE_CHOICE_GAP, ARGUMENT_FIELD_HEIGHT, BUTTON_HEIGHT, BodyRow, Control,
    DEFINITION_EDITOR_HEIGHT, FIELD_HEIGHT, OUTPUT_ROW, REPORT_FONT, REPORT_GAP, REPORT_INSET,
    REPORT_LINE, ROW, ROW_CONTROL_SLOT, ReadingLines, SettingsDialog, output_line_count,
    row_heading_height, uses_standard_field_height, wrapped_lines,
};
use crate::settings::AdvancedField;

impl SettingsDialog {
    pub(super) fn stack_rows(
        &self,
        content: &[Vec<Control>],
        width: f32,
        modal_width: f32,
        unit: f32,
        dpi: f32,
        stack_widget_source: bool,
    ) -> Option<Vec<Vec<Control>>> {
        let editor_page = self.widget_editor_page();
        let widget_editor = editor_page.is_some();
        let widget_elements = editor_page == Some(Control::CustomElements);
        let show_appearance_preview = self.show_appearance_preview();
        let split_preset_shortcuts = self.is_assignments_page() && width / unit < 428.;
        let stack_pane_widgets = self.is_pane_widgets_page() && width / unit < 420.;
        let stack_status_actions = self.is_status_page() && width / unit < 560.;
        let stack_widget_template = widget_editor && modal_width / unit < 816.;
        let stack_advanced_ids =
            editor_page == Some(Control::CustomAdvanced) && modal_width / unit < 816.;
        let stack_appearance_fields = show_appearance_preview && modal_width / dpi <= 496.;
        let element_addition_columns = if width / unit < 350. {
            2
        } else if width / unit < 560. {
            3
        } else {
            5
        };
        let stack_element_additions = widget_elements && element_addition_columns < 5;
        let stack_element_view = widget_elements && width / unit < 420.;
        let stack_widget_choices =
            (self.is_widget_chooser() || self.is_templates_page()) && modal_width <= 396. * dpi;
        (split_preset_shortcuts
            || stack_pane_widgets
            || stack_status_actions
            || stack_widget_source
            || stack_widget_template
            || stack_advanced_ids
            || stack_appearance_fields
            || stack_element_additions
            || stack_element_view
            || stack_widget_choices)
            .then(|| {
                content
                    .iter()
                    .flat_map(|row| match row.as_slice() {
                        [Control::Add, ..] if split_preset_shortcuts => {
                            row.chunks(2).map(<[_]>::to_vec).collect()
                        }
                        [Control::CustomElementAddLabel, ..] if stack_element_additions => row
                            .chunks(element_addition_columns)
                            .map(<[_]>::to_vec)
                            .collect(),
                        [
                            Control::CustomElementPosition,
                            Control::ToggleAllWidgetElements,
                        ] if stack_element_view => {
                            row.iter().map(|&control| vec![control]).collect()
                        }
                        [Control::CustomTemplate, ..]
                        | [Control::LoadWidgetTemplate, Control::CustomPin]
                            if stack_widget_template =>
                        {
                            row.iter().map(|&control| vec![control]).collect()
                        }
                        [Control::CustomIcon, Control::CustomWidth] if stack_appearance_fields => {
                            row.iter().map(|&control| vec![control]).collect()
                        }
                        [Control::CustomAdvancedField(AdvancedField::Id), _]
                            if stack_advanced_ids =>
                        {
                            row.iter().map(|&control| vec![control]).collect()
                        }
                        [first, second]
                            if (stack_pane_widgets && first.pane_widget_group().is_some())
                                || (stack_widget_choices
                                    && matches!(
                                        first,
                                        Control::SelectWidget(_) | Control::SelectTemplate(_)
                                    ))
                                || (stack_status_actions
                                    && *first == Control::AgentStateChoice)
                                || (stack_widget_source
                                    && matches!(
                                        first.element_base(),
                                        Control::CustomExecutable
                                            | Control::CustomInterval
                                            | Control::CustomElementSource
                                    )) =>
                        {
                            vec![vec![*first], vec![*second]]
                        }
                        _ => vec![row.clone()],
                    })
                    .collect::<Vec<_>>()
            })
    }

    pub(super) fn measure_body_rows<'a>(
        &self,
        content: &'a [Vec<Control>],
        report_width: f32,
        unit: f32,
        available: f32,
        preview_height: Option<f32>,
        field_caption_height: impl Fn(&[Control]) -> f32,
    ) -> (Vec<BodyRow<'a>>, Vec<f32>) {
        let editor_page = self.widget_editor_page();
        let widget_editor = editor_page.is_some();
        let widget_elements = editor_page == Some(Control::CustomElements);
        let inline_output = self.inline_widget_output().is_some();
        let argument_gap = ROW - ARGUMENT_FIELD_HEIGHT;
        let mut offsets = vec![0.];
        let mut body_rows = Vec::new();
        let mut push = |row, reading, extent, trailing_gap| {
            let end = offsets.last().copied().unwrap_or_default() + extent;
            body_rows.push(BodyRow {
                controls: row,
                reading,
                visible_end: end - trailing_gap,
            });
            offsets.push(end);
        };
        let mut readings = self.widget_report_readings();
        let mut output_rows = self.output_rows();
        for row in content {
            let caption_height = field_caption_height(row);
            if let [control] = row.as_slice()
                && self.is_widget_report_text(*control)
            {
                let content_width = report_width - 2. * REPORT_INSET * unit;
                let (caption, value) = readings.next().expect("reading for report row");
                let lines = usize::from(caption.is_some())
                    + wrapped_lines(
                        &value,
                        content_width,
                        REPORT_FONT * unit,
                        REPORT_LINE * unit,
                        false,
                    );
                let extent = lines as f32 * REPORT_LINE + REPORT_GAP;
                // Keep short readings together. Oversized readings contribute one
                // scroll stop per shaped line but retain a single logical control.
                if extent <= available {
                    push(
                        row.as_slice(),
                        Some(ReadingLines {
                            first: 0,
                            count: lines,
                            output: false,
                        }),
                        extent,
                        0.,
                    );
                } else {
                    for first in 0..lines {
                        let gap = if first + 1 == lines { REPORT_GAP } else { 0. };
                        push(
                            row.as_slice(),
                            Some(ReadingLines {
                                first,
                                count: 1,
                                output: false,
                            }),
                            REPORT_LINE + gap,
                            0.,
                        );
                    }
                }
                continue;
            }
            if inline_output
                && matches!(row.as_slice(), [Control::CustomDetail(_)])
                && let Some(output) = output_rows.next()
            {
                for first in 0..output_line_count(output, report_width, unit) {
                    push(
                        row.as_slice(),
                        Some(ReadingLines {
                            first,
                            count: 1,
                            output: true,
                        }),
                        OUTPUT_ROW,
                        0.,
                    );
                }
                continue;
            }
            let appearance_choice = row
                .first()
                .and_then(|control| control.widget_appearance_group())
                .is_some();
            let element_buttons =
                widget_elements && row.iter().copied().all(|c| self.is_standard_button(c));
            let extent = match row.as_slice() {
                [Control::SelectAssignment(_), ..] => BUTTON_HEIGHT + 4.,
                _ if appearance_choice => BUTTON_HEIGHT + APPEARANCE_CHOICE_GAP,
                [Control::CustomDetail(0)] if preview_height.is_some() => preview_height.unwrap(),
                [Control::CustomDefinition] => available.min(DEFINITION_EDITOR_HEIGHT),
                [Control::CustomOpenDefinition] => ROW_CONTROL_SLOT,
                [Control::CustomAdvancedField(field), ..] if !field.is_json() => FIELD_HEIGHT + 6.,
                [Control::CustomAdvancedField(field)] if field.is_json() => {
                    use AdvancedField::{Actions, Sources};
                    let height = if matches!(field, Sources | Actions) {
                        114.
                    } else {
                        94.
                    };
                    available.min(height)
                }
                [control] if control.element_base() == Control::CustomElementPosition => 26.,
                [argument @ Control::Argument(_), Control::DropArgument(_)] => {
                    self.argument_height(*argument, available - argument_gap - caption_height)
                        + argument_gap
                }
                _ if row.last().is_some_and(|control| {
                    control.element_card_index().is_some()
                        && control.element_base() == Control::CustomElementRemove
                }) =>
                {
                    ROW_CONTROL_SLOT + 8.
                }
                _ if element_buttons => ROW_CONTROL_SLOT,
                _ => ROW,
            };
            // The final field needs its control slot, but no gap for a following row.
            let trailing_gap = if row.first().is_some_and(
                |control| matches!(control, Control::CustomAdvancedField(field) if field.is_json()),
            ) {
                argument_gap
            } else if appearance_choice {
                APPEARANCE_CHOICE_GAP
            } else if widget_editor
                && extent == ROW
                && row.iter().copied().all(uses_standard_field_height)
            {
                ROW - (ROW_CONTROL_SLOT + FIELD_HEIGHT) / 2.
            } else {
                0.
            };
            push(
                row.as_slice(),
                None,
                row_heading_height(row) + caption_height + extent,
                trailing_gap,
            );
        }
        (body_rows, offsets)
    }
}
