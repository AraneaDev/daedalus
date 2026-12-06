//! The sequential phases of [`SettingsDialog::layout`]: metrics, frame rects,
//! responsive row stacking, row measurement, the scroll window and control placement.

use super::navigation::SettingsNavigation;
use super::{
    APPEARANCE_CHOICE_GAP, APPEARANCE_CHOICE_HEADING_HEIGHT, APPEARANCE_PREVIEW_GAP,
    APPEARANCE_PREVIEW_HEIGHT, BodyRow, DEFINITION_EDITOR_HEIGHT, FIELD_CAPTION_HEIGHT, FOOTER,
    FULL_SCALE_COMPACT_HEIGHT, GUIDANCE, HEADER, MARGIN, MIN_FULL_SCALE_WIDTH,
    PANE_WIDGET_HEADING_HEIGHT, PaneWidgetGroupLayout, REPORT_GAP, ROW, ROW_CONTROL_SLOT,
    ReadingLines, ReadingViewport, SCROLL_GUTTER, SECTION_TITLE, WIDGET_EDITOR_IDLE_FOOTER,
    WIDGET_SECTION_TITLE, WidgetAppearanceGroupLayout, push_reading_viewport, push_row,
    row_heading_height, uses_standard_field_height,
};
use crate::geometry::{
    BUTTON_HEIGHT, FIELD_HEIGHT, MODAL_HEADER_HEIGHT, Rect, modal_header_action,
};
use crate::layout::footer::WidgetFooterPreview;
use crate::settings::reading_text::{
    OUTPUT_ROW, REPORT_FONT, REPORT_INSET, REPORT_LINE, output_line_count, wrapped_lines,
};
use crate::settings::{ARGUMENT_FIELD_HEIGHT, Control, DEFINITION_CAPTION_HEIGHT, SettingsDialog};
use std::borrow::Cow;

/// Page flags, header and footer sizes, the split control rows and the scale unit.
pub(super) struct LayoutMetrics<'a> {
    pub(super) modal: Rect,
    pub(super) dpi: f32,
    pub(super) editor_page: Option<Control>,
    pub(super) widget_editor: bool,
    pub(super) widget_elements: bool,
    pub(super) header_height: f32,
    pub(super) navigation: SettingsNavigation<'a>,
    pub(super) content: &'a [Vec<Control>],
    pub(super) actions: &'a [Control],
    pub(super) recovery: Option<Control>,
    pub(super) json_actions: &'a [Control],
    pub(super) body_inset: f32,
    pub(super) content_inset: f32,
    pub(super) section_height: f32,
    pub(super) stacked_form_fields: bool,
    pub(super) stacked_element_navigation: bool,
    pub(super) section_y: f32,
    pub(super) show_appearance_preview: bool,
    pub(super) preview_height: f32,
    pub(super) body_gap: f32,
    pub(super) guidance_height: f32,
    pub(super) json_actions_height: f32,
    pub(super) recovery_height: f32,
    pub(super) show_footer_hint: bool,
    pub(super) footer_height: f32,
    pub(super) show_first_picker_option: bool,
    pub(super) unit: f32,
}

impl LayoutMetrics<'_> {
    fn field_caption_height(&self, row: &[Control]) -> f32 {
        if (self.stacked_element_navigation && row.first() == Some(&Control::CustomElementTarget))
            || (self.stacked_form_fields
                && matches!(
                    row.first(),
                    Some(
                        Control::Name
                            | Control::Role
                            | Control::Executable
                            | Control::LaunchShell
                            | Control::ExecutablePreset
                            | Control::Argument(_)
                            | Control::WorkspaceName
                            | Control::WorkspaceSplitWidth
                            | Control::PreferenceTheme
                            | Control::PreferenceAgent
                            | Control::PreferenceFont
                    )
                ))
        {
            FIELD_CAPTION_HEIGHT
        } else {
            0.
        }
    }
}

/// The fixed rectangles around the scrolling body.
pub(super) struct FrameRects {
    pub(super) title: Rect,
    pub(super) content_left: f32,
    pub(super) width: f32,
    pub(super) section: Rect,
    pub(super) guidance: Rect,
    pub(super) side_preview_width: f32,
    pub(super) side_preview_x: f32,
    pub(super) preview: Option<Rect>,
    pub(super) top: f32,
    pub(super) footer_top: f32,
    pub(super) report_width: f32,
    pub(super) available: f32,
}

/// Responsive decisions that split wide rows into narrower ones.
pub(super) struct StackingFlags {
    split_preset_shortcuts: bool,
    stack_pane_widgets: bool,
    stack_status_actions: bool,
    stack_widget_source: bool,
    stack_widget_template: bool,
    stack_advanced_ids: bool,
    stack_appearance_fields: bool,
    element_addition_columns: usize,
    stack_element_additions: bool,
    stack_element_view: bool,
    stack_widget_choices: bool,
}

/// Measured body rows and their cumulative scroll offsets in unscaled units.
pub(super) struct BodyRows<'a> {
    pub(super) rows: Vec<BodyRow<'a>>,
    pub(super) offsets: Vec<f32>,
}

/// The visible slice of the body rows.
pub(super) struct ScrollWindow {
    pub(super) total: f32,
    pub(super) max_first_row: usize,
    pub(super) first_row: usize,
    pub(super) end_row: usize,
    pub(super) partial_json_field: Option<Control>,
}

/// Everything control placement produces for the final layout.
pub(super) struct PlacedControls {
    pub(super) controls: Vec<(Control, Rect)>,
    pub(super) rail: Option<Rect>,
    pub(super) field_captions: Vec<(Control, Rect)>,
    pub(super) report_readings: Vec<ReadingViewport>,
    pub(super) output_readings: Vec<ReadingViewport>,
    pub(super) pane_widget_groups: Vec<PaneWidgetGroupLayout>,
    pub(super) widget_appearance_groups: Vec<WidgetAppearanceGroupLayout>,
    pub(super) element_cards: Vec<(usize, Rect)>,
    pub(super) preview_visible: bool,
}

impl StackingFlags {
    pub(super) fn new(
        dialog: &SettingsDialog,
        metrics: &LayoutMetrics<'_>,
        frame: &FrameRects,
    ) -> Self {
        let &LayoutMetrics {
            modal,
            dpi,
            editor_page,
            widget_editor,
            widget_elements,
            show_appearance_preview,
            unit,
            ..
        } = metrics;
        let width = frame.width;
        let split_preset_shortcuts = dialog.is_assignments_page() && width / unit < 428.;
        let stack_pane_widgets = dialog.is_pane_widgets_page() && width / unit < 420.;
        let stack_status_actions = dialog.is_status_page() && width / unit < 560.;
        let stack_widget_source = widget_editor && width / unit < 520.;
        let stack_widget_template = widget_editor && modal.width / unit < 816.;
        let stack_advanced_ids =
            editor_page == Some(Control::CustomAdvanced) && modal.width / unit < 816.;
        let stack_appearance_fields = show_appearance_preview && modal.width / dpi <= 496.;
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
            (dialog.is_widget_chooser() || dialog.is_templates_page()) && modal.width <= 396. * dpi;
        Self {
            split_preset_shortcuts,
            stack_pane_widgets,
            stack_status_actions,
            stack_widget_source,
            stack_widget_template,
            stack_advanced_ids,
            stack_appearance_fields,
            element_addition_columns,
            stack_element_additions,
            stack_element_view,
            stack_widget_choices,
        }
    }

    fn restack_rows(&self, content: &[Vec<Control>]) -> Option<Vec<Vec<Control>>> {
        let &Self {
            split_preset_shortcuts,
            stack_pane_widgets,
            stack_status_actions,
            stack_widget_source,
            stack_widget_template,
            stack_advanced_ids,
            stack_appearance_fields,
            element_addition_columns,
            stack_element_additions,
            stack_element_view,
            stack_widget_choices,
        } = self;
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
                        [
                            Control::CustomAdvancedField(crate::settings::AdvancedField::Id),
                            _,
                        ] if stack_advanced_ids => {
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
}

impl SettingsDialog {
    /// The dialog rows, with the workspace actions moved into the body when no rail shows.
    pub(super) fn layout_rows(&self, modal: Rect, dpi: f32) -> Vec<Vec<Control>> {
        let mut rows = self.rows();
        if self.is_workspace_page() && !SettingsNavigation::uses_rail(modal.width / dpi) {
            let mut workspace_actions = vec![Control::StatusPage];
            if rows[0].contains(&Control::SharingPage) {
                workspace_actions.push(Control::SharingPage);
            }
            rows.insert(rows.len() - 1, workspace_actions);
        }
        rows
    }

    pub(super) fn metrics<'a>(
        &self,
        modal: Rect,
        dpi: f32,
        rows: &'a [Vec<Control>],
    ) -> LayoutMetrics<'a> {
        let editor_page = self.widget_editor_page();
        let widget_editor = editor_page.is_some();
        let widget_elements = editor_page == Some(Control::CustomElements);
        let header = if widget_editor {
            MODAL_HEADER_HEIGHT
        } else {
            HEADER
        };
        let header_height = crate::geometry::modal_header_height(modal, header, dpi);
        let (navigation, content) = rows.split_first().expect("settings navigation");
        let navigation = SettingsNavigation::new(modal.width / dpi, navigation);
        let body_inset = if widget_editor {
            crate::geometry::MODAL_HEADER_INSET
        } else {
            MARGIN
        };
        let content_inset = navigation.content_inset().unwrap_or(body_inset);
        let section_height = if self.is_terminal_launch() {
            0.
        } else if widget_editor {
            WIDGET_SECTION_TITLE
        } else {
            SECTION_TITLE
        };
        let min_inline_width = if self.is_preferences_page() {
            420.
        } else {
            360.
        };
        let stacked_form_fields = (self.is_assignments_page()
            || self.is_workspace_page()
            || self.is_preferences_page()
            || self.is_terminal_launch())
            && modal.width / dpi - MARGIN - content_inset < min_inline_width;
        let stacked_element_navigation = widget_elements && modal.width / dpi < 496.;
        let section_y = navigation.section_top();
        let show_appearance_preview = self.show_appearance_preview();
        let preview_height = if show_appearance_preview {
            APPEARANCE_PREVIEW_HEIGHT + APPEARANCE_PREVIEW_GAP
        } else {
            0.
        };
        let body_gap = if widget_editor { 6. } else { 10. };
        let guidance_height = if self.is_workspace_page()
            || self.is_terminal_launch()
            || self.is_templates_page()
            || matches!(
                self.widget_editor_page(),
                Some(Control::CustomEditorDefinition | Control::CustomElements)
            )
            || (editor_page == Some(Control::CustomAdvanced) && !self.custom.advanced)
            || show_appearance_preview
            || (self.is_preferences_page() && self.profile_preferences.agent_override.is_none())
        {
            0.
        } else {
            GUIDANCE
        };
        // Scroll at the normal UI scale. Shrink only when the viewport is too
        // small to fit one complete row alongside the navigation and actions.
        let row_height = if self.custom.advanced {
            ROW + DEFINITION_CAPTION_HEIGHT
        } else if self.is_pane_widgets_page() {
            ROW + PANE_WIDGET_HEADING_HEIGHT
        } else if show_appearance_preview {
            BUTTON_HEIGHT + APPEARANCE_CHOICE_GAP + APPEARANCE_CHOICE_HEADING_HEIGHT
        } else if stacked_form_fields || stacked_element_navigation {
            ROW + FIELD_CAPTION_HEIGHT
        } else {
            ROW
        };
        let (actions, content) = content.split_last().expect("settings actions");
        let (recovery, actions) = if let [
            recovery @ (Control::CustomReloadDefinition | Control::WorkspaceLoadCurrent),
            actions @ ..,
        ] = actions.as_slice()
        {
            (Some(*recovery), actions)
        } else {
            (None, actions.as_slice())
        };
        let (json_actions, actions) = if matches!(
            actions,
            [
                Control::CustomDiscardDefinition,
                Control::CustomApplyDefinition,
                ..
            ]
        ) {
            actions.split_at(2)
        } else {
            (&[][..], actions)
        };
        let json_actions_height = if json_actions.is_empty() {
            0.
        } else {
            ROW_CONTROL_SLOT
        };
        let recovery_height = if recovery.is_some() { ROW } else { 0. };
        let show_footer_hint = !widget_editor || recovery.is_some() || !self.hint().is_empty();
        let footer_height = if show_footer_hint {
            FOOTER
        } else {
            WIDGET_EDITOR_IDLE_FOOTER
        };
        let picker = self.picker_trigger();
        let show_first_picker_option = (self.is_preferences_page() && picker.is_some())
            || matches!(
                picker.map(Control::element_base),
                Some(
                    Control::CustomTemplate
                        | Control::CustomOutput
                        | Control::CustomPrimaryAction
                        | Control::CustomElementTarget
                        | Control::CustomElementType
                        | Control::CustomElementAction
                )
            );
        let min_height = section_y
            + section_height
            + guidance_height
            + body_gap
            + preview_height
            + FOOTER
            + json_actions_height
            + recovery_height
            + row_height
            + if show_first_picker_option { ROW } else { 0. };
        // Keep navigation and actions stable when a footer message appears or pages change.
        // Taller compact windows can use the normal control size.
        let width_scale = (modal.width / 320.).max(
            (modal.height / FULL_SCALE_COMPACT_HEIGHT).min(modal.width / MIN_FULL_SCALE_WIDTH),
        );
        let unit = dpi
            .min((modal.height - header_height) / min_height.max(navigation.min_height()))
            .min(width_scale);
        LayoutMetrics {
            modal,
            dpi,
            editor_page,
            widget_editor,
            widget_elements,
            header_height,
            navigation,
            content,
            actions,
            recovery,
            json_actions,
            body_inset,
            content_inset,
            section_height,
            stacked_form_fields,
            stacked_element_navigation,
            section_y,
            show_appearance_preview,
            preview_height,
            body_gap,
            guidance_height,
            json_actions_height,
            recovery_height,
            show_footer_hint,
            footer_height,
            show_first_picker_option,
            unit,
        }
    }

    pub(super) fn frame_rects(&self, metrics: &LayoutMetrics<'_>) -> FrameRects {
        let &LayoutMetrics {
            modal,
            widget_elements,
            header_height,
            body_inset,
            content_inset,
            section_height,
            section_y,
            show_appearance_preview,
            preview_height,
            body_gap,
            guidance_height,
            json_actions_height,
            recovery_height,
            footer_height,
            unit,
            ..
        } = metrics;
        let title = Rect::new(
            modal.x + MARGIN * unit,
            modal.y,
            modal.width - 2. * MARGIN * unit,
            header_height,
        );
        let content_left = modal.x + content_inset * unit;
        let width = modal.right() - body_inset * unit - content_left;
        let section = Rect::new(
            content_left,
            title.bottom() + section_y * unit,
            width,
            section_height * unit,
        );
        let guidance = Rect::new(
            section.x,
            section.bottom(),
            section.width,
            guidance_height * unit,
        );
        let content_top = guidance.bottom() + body_gap * unit;
        let side_preview_width = if widget_elements && width / unit >= 650. {
            226. * unit
        } else {
            0.
        };
        let side_preview_x = content_left + width - side_preview_width;
        let width = if side_preview_width > 0. {
            width - side_preview_width - 12. * unit
        } else {
            width
        };
        let preview = show_appearance_preview.then(|| {
            Rect::new(
                content_left,
                content_top,
                width,
                APPEARANCE_PREVIEW_HEIGHT * unit,
            )
        });
        let top = content_top + preview_height * unit;
        let footer_top =
            modal.bottom() - (footer_height + json_actions_height + recovery_height) * unit;
        // A row that fits exactly can be a few ulps taller after scaling the viewport.
        let available = (footer_top - top) / unit + 0.001;
        let report_width = width - SCROLL_GUTTER * unit;
        FrameRects {
            title,
            content_left,
            width,
            section,
            guidance,
            side_preview_width,
            side_preview_x,
            preview,
            top,
            footer_top,
            report_width,
            available,
        }
    }

    /// The body rows after stacking, hiding the preview toggle beside a side preview, and
    /// collapsing composed details behind an inline live preview, plus that preview.
    pub(super) fn body_content<'a>(
        &self,
        metrics: &LayoutMetrics<'a>,
        frame: &FrameRects,
        stacking: &StackingFlags,
    ) -> (Cow<'a, [Vec<Control>]>, Option<WidgetFooterPreview>) {
        let unit = metrics.unit;
        let &FrameRects {
            width,
            side_preview_width,
            available,
            ..
        } = frame;
        let mut content = Cow::Borrowed(metrics.content);
        if let Some(stacked_rows) = stacking.restack_rows(&content) {
            content = Cow::Owned(stacked_rows);
        }
        let show_side_preview = side_preview_width > 0.;
        let hide_preview_toggle = show_side_preview
            && self
                .custom
                .draft
                .as_ref()
                .is_some_and(|draft| !draft.preview_only);
        if hide_preview_toggle {
            content = Cow::Owned(
                content
                    .iter()
                    .filter(|row| row.as_slice() != [Control::CustomToggleElementPreview])
                    .cloned()
                    .collect::<Vec<_>>(),
            );
        }
        let composed = self.composed_detail_count();
        let live_widget_preview = if content
            .iter()
            .any(|row| row.as_slice() == [Control::CustomPreviewHeading])
            && let Some((name, definition, result)) = self.custom.tested_widget_sample()
        {
            WidgetFooterPreview::build(name, definition, result, width - 10. * unit, unit)
                .filter(|preview| preview.bounds.height / unit + ROW + 8. <= available)
        } else {
            None
        };
        if live_widget_preview.is_some() {
            content = Cow::Owned(
                content
                    .iter()
                    .filter(|row| {
                        !matches!(row.as_slice(),
                            [Control::CustomDetail(index)] if *index > 0 && *index < composed
                        )
                    })
                    .cloned()
                    .collect::<Vec<_>>(),
            );
        }
        (content, live_widget_preview)
    }

    pub(super) fn measure_body_rows<'a>(
        &self,
        content: &'a [Vec<Control>],
        metrics: &LayoutMetrics<'_>,
        frame: &FrameRects,
        live_widget_preview: Option<&WidgetFooterPreview>,
    ) -> BodyRows<'a> {
        let &LayoutMetrics {
            widget_editor,
            widget_elements,
            unit,
            ..
        } = metrics;
        let &FrameRects {
            report_width,
            available,
            ..
        } = frame;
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
            let caption_height = metrics.field_caption_height(row);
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
                [Control::CustomDetail(0)] if live_widget_preview.is_some() => {
                    live_widget_preview.unwrap().bounds.height / unit + 8.
                }
                [Control::CustomDefinition] => available.min(DEFINITION_EDITOR_HEIGHT),
                [Control::LaunchArguments | Control::LaunchEnvironment] => available.min(94.),
                [Control::CustomOpenDefinition] => ROW_CONTROL_SLOT,
                [Control::CustomAdvancedField(field), ..] if !field.is_json() => FIELD_HEIGHT + 6.,
                [Control::CustomAdvancedField(field)] if field.is_json() => {
                    use crate::settings::AdvancedField::{Actions, Sources};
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
            let trailing_gap = if row.first().is_some_and(|control| {
                matches!(
                    control,
                    Control::LaunchArguments | Control::LaunchEnvironment
                ) || matches!(control, Control::CustomAdvancedField(field) if field.is_json())
            }) {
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
        BodyRows {
            rows: body_rows,
            offsets,
        }
    }

    pub(super) fn scroll_window(
        &self,
        body: &BodyRows<'_>,
        metrics: &LayoutMetrics<'_>,
        available: f32,
    ) -> ScrollWindow {
        let BodyRows {
            rows: body_rows,
            offsets,
        } = body;
        let show_first_picker_option = metrics.show_first_picker_option;
        let total = body_rows.last().map_or(0., |row| row.visible_end);
        let max_first_row = offsets
            .partition_point(|offset| *offset < total - available)
            .min(body_rows.len().saturating_sub(1));
        let first = if self.first_row == usize::MAX {
            body_rows
                .iter()
                .position(|row| row.controls == [Control::CustomPreviewHeading])
                .unwrap_or(max_first_row)
        } else {
            self.first_row
        };
        let mut first_row = first.min(max_first_row);
        if let Some(row) = body_rows
            .iter()
            .position(|row| row.controls.contains(&self.focus))
        {
            let mut required_end = row + 1;
            if show_first_picker_option
                && body_rows.get(required_end).is_some_and(|row| {
                    row.controls.first().and_then(|control| control.picker()) == Some(self.focus)
                })
            {
                required_end += 1;
            } else if matches!(
                self.focus,
                Control::RunnerDuration | Control::RunnerWarnings
            ) && self.picker_trigger() == Some(self.focus)
            {
                required_end += body_rows[required_end..]
                    .iter()
                    .take_while(|row| {
                        row.controls.first().and_then(|control| control.picker())
                            == Some(self.focus)
                    })
                    .count();
            }
            let visible_end = body_rows[required_end - 1].visible_end;
            let earliest = offsets
                .partition_point(|offset| *offset < visible_end - available)
                .min(row);
            first_row = first_row.clamp(earliest, row).min(max_first_row);
        }
        let mut end_row = body_rows
            .partition_point(|row| row.visible_end <= offsets[first_row] + available)
            .max(first_row + 1)
            .min(body_rows.len());
        // Show the next JSON section when there is room for its caption and first line.
        // Focusing that section still scrolls the complete field into view.
        let partial_json_field = body_rows.get(end_row).and_then(|row| match row.controls {
            [control @ Control::CustomAdvancedField(field)]
                if field.is_json() && offsets[end_row] - offsets[first_row] + 52. <= available =>
            {
                Some(*control)
            }
            _ => None,
        });
        if partial_json_field.is_some() {
            end_row += 1;
        }
        ScrollWindow {
            total,
            max_first_row,
            first_row,
            end_row,
            partial_json_field,
        }
    }

    pub(super) fn place_controls(
        &self,
        metrics: &LayoutMetrics<'_>,
        frame: &FrameRects,
        stacking: &StackingFlags,
        body: &BodyRows<'_>,
        window: &ScrollWindow,
        live_widget_preview: &mut Option<WidgetFooterPreview>,
    ) -> PlacedControls {
        let &LayoutMetrics {
            modal,
            dpi,
            header_height,
            unit,
            ..
        } = metrics;
        let &FrameRects {
            title,
            top,
            side_preview_width,
            side_preview_x,
            ..
        } = frame;
        let mut controls = Vec::new();
        if self.has_header_close() {
            controls.push((
                Control::CloseSettings,
                modal_header_action(
                    Rect {
                        height: title.height,
                        ..modal
                    },
                    dpi,
                ),
            ));
        }
        let body_rect = Rect::new(
            modal.x,
            title.bottom(),
            modal.width,
            modal.height - header_height,
        );
        let rail = metrics
            .navigation
            .append_controls(&mut controls, body_rect, unit);
        let side_preview = side_preview_width > 0.;
        let mut placed = PlacedControls {
            controls,
            rail,
            field_captions: Vec::new(),
            report_readings: Vec::new(),
            output_readings: Vec::new(),
            pane_widget_groups: Vec::new(),
            widget_appearance_groups: Vec::new(),
            element_cards: Vec::new(),
            preview_visible: false,
        };
        if side_preview {
            placed.controls.push((
                Control::CustomPreviewHeading,
                Rect::new(side_preview_x, top, side_preview_width, 29. * unit),
            ));
            if let Some((name, definition, result)) = self.custom.tested_widget_sample() {
                *live_widget_preview =
                    WidgetFooterPreview::build(name, definition, result, side_preview_width, unit);
                if let Some(preview) = live_widget_preview {
                    preview.place(side_preview_x, top + 36. * unit);
                    placed
                        .controls
                        .push((Control::CustomDetail(0), preview.bounds));
                    placed.preview_visible = true;
                }
            } else {
                placed.controls.push((
                    Control::CustomPreviewFreshness,
                    Rect::new(
                        side_preview_x,
                        top + 36. * unit,
                        side_preview_width,
                        29. * unit,
                    ),
                ));
            }
        }
        self.place_body_rows(
            &mut placed,
            metrics,
            frame,
            stacking,
            body,
            window,
            live_widget_preview,
        );
        self.place_footer_actions(&mut placed.controls, metrics, frame);

        for (control, rect) in &mut placed.controls {
            if *control != Control::CloseSettings && self.is_standard_button(*control) {
                *rect = crate::geometry::button_in(*rect, unit);
            } else if uses_standard_field_height(*control) {
                *rect = crate::geometry::field_in(*rect, unit);
            }
        }
        placed
    }

    #[allow(clippy::too_many_arguments)]
    fn place_body_rows(
        &self,
        placed: &mut PlacedControls,
        metrics: &LayoutMetrics<'_>,
        frame: &FrameRects,
        stacking: &StackingFlags,
        body: &BodyRows<'_>,
        window: &ScrollWindow,
        live_widget_preview: &mut Option<WidgetFooterPreview>,
    ) {
        let unit = metrics.unit;
        let &FrameRects {
            content_left,
            width,
            top,
            footer_top,
            side_preview_width,
            report_width,
            ..
        } = frame;
        let &ScrollWindow {
            max_first_row,
            first_row,
            end_row,
            ..
        } = window;
        let BodyRows {
            rows: body_rows,
            offsets,
        } = body;
        let PlacedControls {
            controls,
            field_captions,
            report_readings,
            output_readings,
            pane_widget_groups,
            widget_appearance_groups,
            element_cards,
            preview_visible,
            ..
        } = placed;
        let side_preview = side_preview_width > 0.;
        let stack_widget_source = stacking.stack_widget_source;
        let argument_gap = ROW - ARGUMENT_FIELD_HEIGHT;
        for (index, row) in body_rows.iter().enumerate().take(end_row).skip(first_row) {
            let row_top = top + (offsets[index] - offsets[first_row]) * unit;
            if let Some(lines) = &row.reading {
                let (readings, pitch) = if lines.output {
                    (&mut *output_readings, OUTPUT_ROW)
                } else {
                    (&mut *report_readings, REPORT_LINE)
                };
                push_reading_viewport(
                    readings,
                    controls,
                    row.controls[0],
                    Rect::new(
                        content_left,
                        row_top,
                        report_width,
                        lines.count as f32 * pitch * unit,
                    ),
                    lines.first,
                );
                continue;
            }
            let row_width = if max_first_row > 0 {
                width - SCROLL_GUTTER * unit
            } else {
                width
            };
            let row = row.controls;
            let card = row[0].element_card_index();
            if let Some(card_index) = card {
                let gap = if row
                    .last()
                    .is_some_and(|control| control.element_base() == Control::CustomElementRemove)
                {
                    8.
                } else {
                    0.
                };
                let bottom = top + (offsets[index + 1] - offsets[first_row] - gap) * unit;
                if let Some((_, bounds)) = element_cards
                    .last_mut()
                    .filter(|(index, _)| *index == card_index)
                {
                    bounds.height = bottom - bounds.y;
                } else {
                    element_cards.push((
                        card_index,
                        Rect::new(content_left, row_top, row_width, bottom - row_top),
                    ));
                }
            }
            let card_inset = if card.is_some() { 8. * unit } else { 0. };
            let row_left = content_left + card_inset;
            let row_width = row_width - 2. * card_inset;
            let heading_height = row_heading_height(row) * unit;
            let caption_height = metrics.field_caption_height(row) * unit;
            let y = row_top + heading_height + caption_height;
            if caption_height > 0. {
                field_captions.push((
                    row[0],
                    Rect::new(content_left, row_top, row_width, caption_height),
                ));
            }
            if let Some(group) = row.first().and_then(|control| control.pane_widget_group()) {
                let bottom =
                    (top + (offsets[index + 1] - offsets[first_row]) * unit).min(footer_top);
                if let Some(section) = pane_widget_groups
                    .last_mut()
                    .filter(|section| section.group == group)
                {
                    section.bounds.height = bottom - section.bounds.y;
                } else {
                    pane_widget_groups.push(PaneWidgetGroupLayout {
                        group,
                        bounds: Rect::new(content_left, row_top, row_width, bottom - row_top),
                        heading: (heading_height > 0.)
                            .then(|| Rect::new(content_left, row_top, row_width, heading_height)),
                    });
                }
            }
            if let Some(group) = row
                .first()
                .and_then(|control| control.widget_appearance_group())
            {
                widget_appearance_groups.push(WidgetAppearanceGroupLayout {
                    group,
                    bounds: Rect::new(
                        content_left,
                        row_top,
                        row_width,
                        heading_height + BUTTON_HEIGHT * unit,
                    ),
                    heading: Rect::new(content_left, row_top, row_width, heading_height),
                });
            }
            if row.len() == 1 && row[0].element_base() == Control::CustomElementPosition {
                controls.push((row[0], Rect::new(row_left, y, row_width, 22. * unit)));
            } else if let [
                argument @ Control::Argument(_),
                remove @ Control::DropArgument(_),
            ] = row
            {
                let size = ARGUMENT_FIELD_HEIGHT * unit;
                let height =
                    (offsets[index + 1] - offsets[index] - argument_gap) * unit - caption_height;
                controls.push((
                    *argument,
                    Rect::new(content_left, y, row_width - size - 7. * unit, height),
                ));
                controls.push((
                    *remove,
                    Rect::new(content_left + row_width - size, y, size, size),
                ));
            } else if let [control] = row
                && control.is_text_editor()
            {
                let height = ((offsets[index + 1] - offsets[index] - argument_gap) * unit)
                    .min(footer_top - y);
                controls.push((*control, Rect::new(content_left, y, row_width, height)));
            } else if side_preview
                && matches!(
                    row,
                    [Control::CustomPreviewHeading | Control::CustomDetail(0)]
                )
            {
                continue;
            } else if row == [Control::CustomDetail(0)]
                && let Some(preview) = live_widget_preview
            {
                preview.place(content_left, y + 4. * unit);
                controls.push((Control::CustomDetail(0), preview.bounds));
                *preview_visible = true;
            } else {
                let row_width = if matches!(
                    row,
                    [Control::RetryPresetLaunch | Control::ServiceWidget | Control::RunnerWidget]
                ) {
                    row_width.min(192. * unit)
                } else if row == [Control::CustomOpenDefinition] {
                    row_width.min(166. * unit)
                } else {
                    row_width
                };
                let inset =
                    if !stack_widget_source && matches!(row, [Control::ChooseWidgetOutput(_)]) {
                        (row_width + 7. * unit) * 0.5
                    } else {
                        0.
                    };
                push_row(controls, row, row_left + inset, y, row_width - inset, unit);
            }
        }
    }

    fn place_footer_actions(
        &self,
        controls: &mut Vec<(Control, Rect)>,
        metrics: &LayoutMetrics<'_>,
        frame: &FrameRects,
    ) {
        let &LayoutMetrics {
            modal,
            widget_editor,
            actions,
            recovery,
            json_actions,
            json_actions_height,
            recovery_height,
            unit,
            ..
        } = metrics;
        let &FrameRects {
            content_left,
            width,
            ..
        } = frame;
        let actions_width = if self.widget_exit_prompt().is_some() {
            width.min(320. * unit)
        } else if self.template_edit.is_some() {
            width.min(468. * unit)
        } else if widget_editor {
            width.min(424. * unit)
        } else if actions.contains(&Control::StatusBack) {
            width.min(256. * unit)
        } else if actions == [Control::ApplyPreferenceFont] {
            width.min(158. * unit)
        } else {
            width
        };
        if let Some(recovery) = recovery {
            let recovery_width = width.min(216. * unit);
            push_row(
                controls,
                &[recovery],
                content_left + width - recovery_width,
                modal.bottom() - (48. + json_actions_height + recovery_height) * unit,
                recovery_width,
                unit,
            );
        }
        if !json_actions.is_empty() {
            let json_width = width.min(250. * unit);
            push_row(
                controls,
                json_actions,
                content_left + width - json_width,
                modal.bottom() - (48. + json_actions_height) * unit,
                json_width,
                unit,
            );
        }
        push_row(
            controls,
            actions,
            content_left + width - actions_width,
            modal.bottom() - 48. * unit,
            actions_width,
            unit,
        );
    }
}
