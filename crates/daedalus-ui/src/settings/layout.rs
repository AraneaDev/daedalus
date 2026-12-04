mod navigation;

use super::{
    ARGUMENT_FIELD_HEIGHT, Control, DEFINITION_CAPTION_HEIGHT, OutputRow, PaneWidgetGroup,
    SettingsDialog, WidgetAppearanceGroup,
};
use crate::layout::{
    BUTTON_HEIGHT, FIELD_HEIGHT, MODAL_HEADER_HEIGHT, Rect, footer::WidgetFooterPreview,
    modal_header_action,
};
use daedalus_proto::StatusLevel;
use daedalus_proto::workbench::{WidgetDisplay, WidgetResult};
use std::collections::HashMap;
use winit::keyboard::{Key, NamedKey};

const MIN_FULL_SCALE_WIDTH: f32 = 296.;
const FULL_SCALE_COMPACT_HEIGHT: f32 = 480.;
const MAX_WIDTH: f32 = 940.;
const MAX_HEIGHT: f32 = 710.;
const MARGIN: f32 = 18.;
const HEADER: f32 = 54.;
const SECTION_TITLE: f32 = 34.;
const WIDGET_SECTION_TITLE: f32 = 22.;
const GUIDANCE: f32 = 36.;
const ROW: f32 = 42.;
const ROW_CONTROL_SLOT: f32 = 36.;
const FIELD_CAPTION_HEIGHT: f32 = 20.;
const PANE_WIDGET_HEADING_HEIGHT: f32 = 24.;
const APPEARANCE_CHOICE_HEADING_HEIGHT: f32 = 22.;
const APPEARANCE_CHOICE_GAP: f32 = 8.;
const FOOTER: f32 = 83.;
const WIDGET_EDITOR_IDLE_FOOTER: f32 = 50.;
const APPEARANCE_PREVIEW_HEIGHT: f32 = 38.;
const APPEARANCE_PREVIEW_GAP: f32 = 8.;
const DEFINITION_EDITOR_HEIGHT: f32 = 280.;
const OUTPUT_HEADER: f32 = 44.;
pub(crate) const OUTPUT_ROW: f32 = 22.;
pub(crate) const OUTPUT_INSET: f32 = 11.;
pub(crate) const OUTPUT_CODE_FONT: f32 = 13.;
pub(crate) const OUTPUT_CAPTION_FONT: f32 = 12.;
pub(crate) const OUTPUT_VALUE_FONT: f32 = 14.;
const OUTPUT_FOOTER: f32 = 64.;
const OUTPUT_GUIDANCE: f32 = 32.;
pub(crate) const REPORT_FONT: f32 = 13.;
pub(crate) const REPORT_LINE: f32 = 18.;
pub(crate) const REPORT_INSET: f32 = 11.;
const REPORT_GAP: f32 = 6.;
const SCROLL_GUTTER: f32 = 10.;

type WrappedTextStyle = (u32, u32, u32, bool);

struct WrappedTextMeasure {
    fonts: glyphon::FontSystem,
    lines: HashMap<WrappedTextStyle, HashMap<String, usize>>,
    cached_lines: usize,
    cached_bytes: usize,
}

thread_local! {
    static WRAPPED_TEXT: std::cell::RefCell<WrappedTextMeasure> = std::cell::RefCell::new(WrappedTextMeasure {
        fonts: glyphon::FontSystem::new(),
        lines: Default::default(),
        cached_lines: 0,
        cached_bytes: 0,
    });
}

pub(crate) fn wrapped_lines(
    text: &str,
    width: f32,
    font: f32,
    line_height: f32,
    monospace: bool,
) -> usize {
    use glyphon::{Attrs, Buffer, Family, Metrics, Shaping, cosmic_text::Wrap};

    WRAPPED_TEXT.with_borrow_mut(|cache| {
        let style = (
            width.to_bits(),
            font.to_bits(),
            line_height.to_bits(),
            monospace,
        );
        if let Some(lines) = cache.lines.get(&style).and_then(|lines| lines.get(text)) {
            return *lines;
        }
        let mut buffer = Buffer::new(&mut cache.fonts, Metrics::new(font, line_height));
        buffer.set_wrap(Wrap::WordOrGlyph);
        buffer.set_size(Some(width.max(1.)), None);
        let family = if monospace {
            Family::Monospace
        } else {
            Family::SansSerif
        };
        buffer.set_text(text, &Attrs::new().family(family), Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut cache.fonts, false);
        let lines = buffer.layout_runs().count().max(1);
        const CACHE_BYTES: usize = 1024 * 1024;
        if cache.cached_lines == 65_536 || cache.cached_bytes + text.len() > CACHE_BYTES {
            cache.lines.clear();
            cache.cached_lines = 0;
            cache.cached_bytes = 0;
        }
        if text.len() <= CACHE_BYTES {
            cache
                .lines
                .entry(style)
                .or_default()
                .insert(text.to_owned(), lines);
            cache.cached_lines += 1;
            cache.cached_bytes += text.len();
        }
        lines
    })
}

pub(crate) fn output_caption_width(width: f32, unit: f32) -> f32 {
    (152. * unit).min(width * 0.42)
}

fn output_line_count(row: OutputRow<'_>, width: f32, unit: f32) -> usize {
    let count = |text, span, font, monospace| {
        wrapped_lines(
            text,
            span - 2. * OUTPUT_INSET * unit,
            font * unit,
            OUTPUT_ROW * unit,
            monospace,
        )
    };
    match row {
        OutputRow::Metadata(caption, value) => {
            let caption_width = output_caption_width(width, unit);
            count(caption, caption_width, OUTPUT_CAPTION_FONT, false).max(count(
                value,
                width - caption_width,
                OUTPUT_VALUE_FONT,
                false,
            ))
        }
        OutputRow::Heading(text) => count(text, width, OUTPUT_VALUE_FONT, false),
        OutputRow::Code(text) => count(text, width, OUTPUT_CODE_FONT, true),
    }
}

pub(crate) struct ReadingViewport {
    pub control: Control,
    pub bounds: Rect,
    pub first_line: usize,
}

struct BodyRow<'a> {
    controls: &'a [Control],
    reading: Option<ReadingLines>,
    visible_end: f32,
}

fn uses_standard_field_height(control: Control) -> bool {
    (control.field_label().is_some() && !control.is_multiline_field())
        || control.picker() == Some(control)
}

struct ReadingLines {
    first: usize,
    count: usize,
    output: bool,
}

pub struct SettingsLayout {
    pub modal: Rect,
    pub unit: f32,
    pub title: Rect,
    pub section: Rect,
    pub guidance: Rect,
    pub navigation: Rect,
    pub hint: Rect,
    pub rail: Option<Rect>,
    pub preview: Option<Rect>,
    pub live_widget_preview: Option<WidgetFooterPreview>,
    pub(crate) report_readings: Vec<ReadingViewport>,
    pub(crate) output_readings: Vec<ReadingViewport>,
    pub scrollbar: Option<(Rect, Rect)>,
    pub controls: Vec<(Control, Rect)>,
    pub(crate) field_captions: Vec<(Control, Rect)>,
    pub pane_widget_groups: Vec<PaneWidgetGroupLayout>,
    pub widget_appearance_groups: Vec<WidgetAppearanceGroupLayout>,
    pub element_cards: Vec<(usize, Rect)>,
    pub(super) first_row: usize,
    pub(super) max_first_row: usize,
    end_row: usize,
    partial_json_field: Option<Control>,
    scroll_offsets: Option<Vec<f32>>,
    last_report_row: Option<usize>,
}

fn push_reading_viewport(
    readings: &mut Vec<ReadingViewport>,
    controls: &mut Vec<(Control, Rect)>,
    control: Control,
    bounds: Rect,
    first_line: usize,
) {
    if let Some(viewport) = readings
        .last_mut()
        .filter(|viewport| viewport.control == control)
    {
        viewport.bounds.height = bounds.bottom() - viewport.bounds.y;
        controls.last_mut().unwrap().1 = viewport.bounds;
    } else {
        readings.push(ReadingViewport {
            control,
            bounds,
            first_line,
        });
        controls.push((control, bounds));
    }
}

impl SettingsLayout {
    fn page_rows(&self) -> usize {
        self.end_row
            .saturating_sub(self.first_row)
            .saturating_sub(1)
            .max(1)
    }

    pub fn scroll_fraction_after_pages(&self, pages: isize) -> f32 {
        let max = self.max_first_row;
        if max == 0 {
            return 0.;
        }
        let page = self.page_rows() as isize;
        let row = self
            .first_row
            .saturating_add_signed(page.saturating_mul(pages))
            .min(max);
        self.scroll_offsets.as_ref().map_or_else(
            || row as f32 / max as f32,
            |offsets| offsets[row] / offsets[max],
        )
    }

    pub fn scrollbar_hit(&self, x: f32, y: f32) -> bool {
        self.scrollbar.is_some_and(|(track, _)| {
            let width = 9. * self.unit;
            Rect::new(track.right() - width, track.y, width, track.height).contains(x, y)
        })
    }
}

fn scrollbar_thumb(track: Rect, unit: f32, visible: f32, fraction: f32) -> Rect {
    let height = (track.height * visible).clamp((18. * unit).min(track.height), track.height);
    let y = track.y + (track.height - height) * fraction;
    Rect::new(track.x, y, track.width, height)
}

pub struct PaneWidgetGroupLayout {
    pub group: PaneWidgetGroup,
    pub bounds: Rect,
    pub heading: Option<Rect>,
}

pub struct WidgetAppearanceGroupLayout {
    pub group: WidgetAppearanceGroup,
    pub bounds: Rect,
    pub heading: Rect,
}

pub(crate) struct AppearanceSample {
    pub name: String,
    pub bounds: Rect,
    pub display: WidgetDisplay,
    pub result: WidgetResult,
}

impl SettingsDialog {
    pub fn modal_rect(&self, w: f32, h: f32, dpi: f32) -> Rect {
        let width_limit = if self.is_terminal_launch() {
            560.
        } else {
            MAX_WIDTH
        };
        let width = (w - 24. * dpi).max(1.).min(width_limit * dpi);
        let preferred_height = if let Some(form) = &self.terminal_launch {
            if form.advanced { 610. } else { 418. }
        } else if self.is_standalone_output() {
            let rows = self.detail_line_count();
            let minimum = if self.is_runner_output() { 220. } else { 154. };
            (OUTPUT_HEADER
                + 20.
                + 28.
                + rows as f32 * OUTPUT_ROW
                + self.output_footer_height(width, dpi))
            .clamp(minimum, MAX_HEIGHT)
        } else {
            MAX_HEIGHT
        };
        let height = (h - 24. * dpi).max(1.).min(preferred_height * dpi);
        Rect::new((w - width) * 0.5, (h - height) * 0.5, width, height)
    }

    pub fn layout(&self, modal: Rect, dpi: f32) -> SettingsLayout {
        if self.is_standalone_output() {
            return self.output_layout(modal, dpi);
        }
        let editor_page = self.widget_editor_page();
        let widget_editor = editor_page.is_some();
        let widget_elements = editor_page == Some(Control::CustomElements);
        let header = if widget_editor {
            MODAL_HEADER_HEIGHT
        } else {
            HEADER
        };
        let header_height = crate::layout::modal_header_height(modal, header, dpi);
        let mut rows = self.rows();
        if self.is_workspace_page() && !navigation::SettingsNavigation::uses_rail(modal.width / dpi)
        {
            let mut workspace_actions = vec![Control::StatusPage];
            if rows[0].contains(&Control::SharingPage) {
                workspace_actions.push(Control::SharingPage);
            }
            rows.insert(rows.len() - 1, workspace_actions);
        }
        let (navigation, content) = rows.split_first().expect("settings navigation");
        let navigation = navigation::SettingsNavigation::new(modal.width / dpi, navigation);
        let body_inset = if widget_editor {
            crate::layout::MODAL_HEADER_INSET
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

        let split_preset_shortcuts = self.is_assignments_page() && width / unit < 428.;
        let stack_pane_widgets = self.is_pane_widgets_page() && width / unit < 420.;
        let stack_status_actions = self.is_status_page() && width / unit < 560.;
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
            (self.is_widget_chooser() || self.is_templates_page()) && modal.width <= 396. * dpi;
        let stacked_rows = (split_preset_shortcuts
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
                        [Control::CustomAdvancedField(super::AdvancedField::Id), _]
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
            });
        let content = stacked_rows.as_deref().unwrap_or(content);
        let show_side_preview = side_preview_width > 0.;
        let hide_preview_toggle = show_side_preview
            && self
                .custom
                .draft
                .as_ref()
                .is_some_and(|draft| !draft.preview_only);
        let wide_elements = hide_preview_toggle.then(|| {
            content
                .iter()
                .filter(|row| row.as_slice() != [Control::CustomToggleElementPreview])
                .cloned()
                .collect::<Vec<_>>()
        });
        let content = wide_elements.as_deref().unwrap_or(content);
        let inline_output = self.inline_widget_output().is_some();
        // A row that fits exactly can be a few ulps taller after scaling the viewport.
        let available = (footer_top - top) / unit + 0.001;
        let composed = self.composed_detail_count();
        let mut live_widget_preview = if content
            .iter()
            .any(|row| row.as_slice() == [Control::CustomPreviewHeading])
            && let Some((name, definition, result)) = self.custom.tested_widget_sample()
        {
            WidgetFooterPreview::build(name, definition, result, width - 10. * unit, unit)
                .filter(|preview| preview.bounds.height / unit + ROW + 8. <= available)
        } else {
            None
        };
        let preview_rows = live_widget_preview.as_ref().map(|_| {
            content
                .iter()
                .filter(|row| {
                    !matches!(row.as_slice(),
                        [Control::CustomDetail(index)] if *index > 0 && *index < composed
                    )
                })
                .cloned()
                .collect::<Vec<_>>()
        });
        let content = preview_rows.as_deref().unwrap_or(content);
        let argument_gap = ROW - ARGUMENT_FIELD_HEIGHT;
        let field_caption_height = |row: &[Control]| {
            if (stacked_element_navigation && row.first() == Some(&Control::CustomElementTarget))
                || (stacked_form_fields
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
        };
        let mut offsets = vec![0.];
        let mut body_rows = Vec::new();
        let report_width = width - SCROLL_GUTTER * unit;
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
                [Control::CustomDetail(0)] if live_widget_preview.is_some() => {
                    live_widget_preview.as_ref().unwrap().bounds.height / unit + 8.
                }
                [Control::CustomDefinition] => available.min(DEFINITION_EDITOR_HEIGHT),
                [Control::LaunchArguments | Control::LaunchEnvironment] => available.min(94.),
                [Control::CustomOpenDefinition] => ROW_CONTROL_SLOT,
                [Control::CustomAdvancedField(field), ..] if !field.is_json() => FIELD_HEIGHT + 6.,
                [Control::CustomAdvancedField(field)] if field.is_json() => {
                    use super::AdvancedField::{Actions, Sources};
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
        let body = Rect::new(
            modal.x,
            title.bottom(),
            modal.width,
            modal.height - header_height,
        );
        let rail = navigation.append_controls(&mut controls, body, unit);
        let mut pane_widget_groups: Vec<PaneWidgetGroupLayout> = Vec::new();
        let mut widget_appearance_groups = Vec::new();
        let mut element_cards: Vec<(usize, Rect)> = Vec::new();
        let side_preview = show_side_preview;
        let mut preview_visible = false;
        if side_preview {
            controls.push((
                Control::CustomPreviewHeading,
                Rect::new(side_preview_x, top, side_preview_width, 29. * unit),
            ));
            if let Some((name, definition, result)) = self.custom.tested_widget_sample() {
                live_widget_preview =
                    WidgetFooterPreview::build(name, definition, result, side_preview_width, unit);
                if let Some(preview) = &mut live_widget_preview {
                    preview.place(side_preview_x, top + 36. * unit);
                    controls.push((Control::CustomDetail(0), preview.bounds));
                    preview_visible = true;
                }
            } else {
                controls.push((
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
        let mut field_captions = Vec::new();
        let mut report_readings = Vec::new();
        let mut output_readings = Vec::new();
        for (index, row) in body_rows.iter().enumerate().take(end_row).skip(first_row) {
            let row_top = top + (offsets[index] - offsets[first_row]) * unit;
            if let Some(lines) = &row.reading {
                let (readings, pitch) = if lines.output {
                    (&mut output_readings, OUTPUT_ROW)
                } else {
                    (&mut report_readings, REPORT_LINE)
                };
                push_reading_viewport(
                    readings,
                    &mut controls,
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
            let caption_height = field_caption_height(row) * unit;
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
                && let Some(preview) = &mut live_widget_preview
            {
                preview.place(content_left, y + 4. * unit);
                controls.push((Control::CustomDetail(0), preview.bounds));
                preview_visible = true;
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
                push_row(
                    &mut controls,
                    row,
                    row_left + inset,
                    y,
                    row_width - inset,
                    unit,
                );
            }
        }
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
                &mut controls,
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
                &mut controls,
                json_actions,
                content_left + width - json_width,
                modal.bottom() - (48. + json_actions_height) * unit,
                json_width,
                unit,
            );
        }
        push_row(
            &mut controls,
            actions,
            content_left + width - actions_width,
            modal.bottom() - 48. * unit,
            actions_width,
            unit,
        );

        for (control, rect) in &mut controls {
            if *control != Control::CloseSettings && self.is_standard_button(*control) {
                *rect = crate::layout::button_in(*rect, unit);
            } else if uses_standard_field_height(*control) {
                *rect = crate::layout::field_in(*rect, unit);
            }
        }

        let scrollbar = (max_first_row > 0).then(|| {
            let track = Rect::new(
                modal.right() - (MARGIN + 4.) * unit,
                top,
                3. * unit,
                footer_top - top,
            );
            let thumb = scrollbar_thumb(
                track,
                unit,
                available / total,
                offsets[first_row] / offsets[max_first_row],
            );
            (track, thumb)
        });

        SettingsLayout {
            modal,
            unit,
            title,
            section,
            guidance,
            navigation: rail.unwrap_or_else(|| {
                Rect::new(
                    title.x,
                    title.bottom(),
                    title.width,
                    section.y - title.bottom(),
                )
            }),
            hint: Rect::new(
                content_left,
                footer_top,
                width,
                if show_footer_hint { 29. * unit } else { 0. },
            ),
            rail,
            preview: preview.map(|mut preview| {
                if max_first_row > 0 {
                    preview.width -= SCROLL_GUTTER * unit;
                }
                preview
            }),
            live_widget_preview: live_widget_preview.filter(|_| preview_visible),
            report_readings,
            output_readings,
            scrollbar,
            controls,
            field_captions,
            pane_widget_groups,
            widget_appearance_groups,
            element_cards,
            first_row,
            max_first_row,
            end_row,
            partial_json_field,
            scroll_offsets: scrollbar.map(|_| offsets),
            last_report_row: body_rows
                .iter()
                .rposition(|row| row.reading.as_ref().is_some_and(|reading| !reading.output)),
        }
    }

    pub fn controls(&self, modal: Rect) -> impl Iterator<Item = (Control, Rect)> + use<> {
        self.layout(modal, 1.).controls.into_iter()
    }

    fn stacked_runner_footer(&self, width: f32, dpi: f32) -> bool {
        let minimum = if self.runner_assignment.is_some() {
            606.
        } else {
            536.
        };
        width <= minimum * dpi
    }

    fn output_footer_height(&self, width: f32, dpi: f32) -> f32 {
        if self.is_runner_output() {
            OUTPUT_FOOTER
                + if self.stacked_runner_footer(width, dpi) {
                    crate::layout::FIELD_HEIGHT + 8.
                } else {
                    0.
                }
        } else {
            MARGIN
        }
    }

    fn output_layout(&self, modal: Rect, dpi: f32) -> SettingsLayout {
        let footer_height = self.output_footer_height(modal.width, dpi);
        let header_height = crate::layout::modal_header_height(modal, OUTPUT_HEADER, dpi);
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
                *rect = crate::layout::button_in(*rect, unit);
            }
            let close = controls[first_action].1;
            let gap = 8. * unit;
            let height = crate::layout::FIELD_HEIGHT * unit;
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

    pub fn scroll_at(&mut self, steps: isize, w: f32, h: f32, dpi: f32) {
        self.scroll_at_with_pointer(steps, w, h, dpi, None);
    }

    pub fn scroll_at_with_pointer(
        &mut self,
        steps: isize,
        w: f32,
        h: f32,
        dpi: f32,
        pointer: Option<(f32, f32)>,
    ) {
        let modal = self.modal_rect(w, h, dpi);
        let layout = self.layout(modal, dpi);
        if let Some((control, rect)) = layout.controls.iter().find(|(control, rect)| {
            *control == Control::CustomDefinition
                || (control.is_text_editor() && pointer.is_some_and(|(x, y)| rect.contains(x, y)))
        }) && (self.scroll_text_editor(
            *control,
            steps.saturating_neg(),
            rect.height / layout.unit,
        ) || *control == Control::CustomDefinition)
        {
            return;
        }
        let first_row = layout
            .first_row
            .saturating_add_signed(steps.saturating_neg());
        self.scroll_to(first_row, &layout, dpi);
    }

    pub fn scroll_output_key(&mut self, key: &Key, w: f32, h: f32, dpi: f32) -> bool {
        use NamedKey::{ArrowDown, ArrowUp, End, Home, PageDown, PageUp};
        let Key::Named(key @ (ArrowUp | ArrowDown | PageUp | PageDown | Home | End)) = key else {
            return false;
        };
        let custom_readings = (self.is_custom_page() || self.template_edit.is_some())
            && (self.inline_widget_output().is_some()
                || (self.custom.sharing && !self.custom.import_lines().is_empty())
                || (!self.custom.advanced && self.custom.has_current_widget_test()));
        let template_list = self.is_templates_page() && self.template_edit.is_none();
        let scrollable = self.is_standalone_output()
            || self.is_widget_report()
            || self.is_diagnostics_page()
            || self.is_assignments_page()
            || self.is_widget_chooser()
            || self.is_terminal_launch()
            || template_list
            || (self.is_preferences_page() && matches!(key, PageUp | PageDown | Home | End))
            || custom_readings;
        if !scrollable {
            return false;
        }
        if self.focus.field_label().is_some() || self.picker_trigger().is_some() {
            return false;
        }
        let modal = self.modal_rect(w, h, dpi);
        let layout = self.layout(modal, dpi);
        let page = layout.page_rows();
        let first_row = match key {
            ArrowUp => layout.first_row.saturating_sub(1),
            ArrowDown => layout.first_row + 1,
            PageUp => layout.first_row.saturating_sub(page),
            PageDown => layout.first_row + page,
            Home => 0,
            End => layout.last_report_row.unwrap_or(layout.max_first_row),
            _ => unreachable!("only scroll keys reach this branch"),
        };
        self.scroll_to(first_row, &layout, dpi);
        true
    }

    pub fn scroll_to_fraction(&mut self, fraction: f32, layout: &SettingsLayout, dpi: f32) {
        let max = layout.max_first_row;
        let fraction = fraction.clamp(0., 1.);
        let first = if let Some(offsets) = &layout.scroll_offsets {
            let target = offsets[max] * fraction;
            let upper = offsets[..=max].partition_point(|&offset| offset < target);
            let lower = upper.saturating_sub(1);
            if target - offsets[lower] < offsets[upper] - target {
                lower
            } else {
                upper
            }
        } else {
            (max as f32 * fraction).round() as usize
        };
        self.scroll_to(first, layout, dpi);
    }

    fn scroll_to(&mut self, first_row: usize, layout: &SettingsLayout, dpi: f32) {
        let first_row = first_row.min(layout.max_first_row);
        if first_row == layout.first_row {
            return;
        }
        self.first_row = first_row;
        self.revision = self.revision.wrapping_add(1);
        self.scroll_revisions = self.scroll_revisions.wrapping_add(1);
        let previous_focus = self.focus;
        self.focus = if self.is_standalone_output() {
            Control::Cancel
        } else if self.is_widget_report() {
            Control::CloseSettings
        } else {
            self.page_control()
        };
        let viewport = self.layout(layout.modal, dpi);
        let visible = viewport.controls;
        if self.enabled(previous_focus)
            && viewport.partial_json_field != Some(previous_focus)
            && visible
                .iter()
                .any(|(control, _)| *control == previous_focus)
        {
            self.focus = previous_focus;
        } else {
            if let Some(trigger) = self.picker_trigger().filter(|control| {
                matches!(
                    control.element_base(),
                    Control::Role
                        | Control::LaunchPreset
                        | Control::ExecutablePreset
                        | Control::PreferenceTheme
                        | Control::PreferenceAgent
                        | Control::CustomTemplate
                        | Control::CustomOutput
                        | Control::CustomPrimaryAction
                        | Control::CustomElementTarget
                        | Control::CustomElementType
                        | Control::CustomElementAction
                )
            }) && let Some((control, _)) = visible
                .iter()
                .find(|(control, _)| control.picker() == Some(trigger))
            {
                self.focus = *control;
            }
            self.dismiss_picker_outside(self.focus);
            // Keep keyboard activation on a visible, non-destructive control
            // after the user scrolls the previously focused field off screen.
            self.from_end = 0;
            self.select_all = false;
        }
    }

    pub(crate) fn appearance_sample(&self, area: Rect, unit: f32) -> Option<AppearanceSample> {
        let draft = self.custom.draft.as_ref()?;
        let mut display = draft.definition.display.clone();
        // Show a stable sample with the current draft appearance. Runtime
        // values and composed element data are exercised by Run test.
        display.elements.clear();
        if let Ok(appearance) = draft.validated_appearance() {
            display.appearance = appearance;
        }
        display.icon = (!draft.icon.trim().is_empty()).then(|| draft.icon.trim().to_owned());
        let inset = 4. * unit;
        let available = (area.width - 2. * inset).max(0.);
        let width = display.appearance.width.map_or(190., f32::from) * unit;
        let height = (24. * unit).min(area.height);
        Some(AppearanceSample {
            name: self.appearance_preview_name()?.to_owned(),
            bounds: Rect {
                x: area.x + inset,
                y: area.y + (area.height - height) * 0.5,
                width: width.min(available),
                height,
            },
            display,
            result: WidgetResult {
                label: "Ready".into(),
                level: StatusLevel::Ok,
                details: Vec::new(),
                observed_keys: Default::default(),
                element_values: Default::default(),
            },
        })
    }

    fn show_appearance_preview(&self) -> bool {
        (self.is_custom_page() || self.template_edit.is_some())
            && self
                .custom
                .draft
                .as_ref()
                .is_some_and(|draft| draft.editing_appearance)
    }
}

fn row_heading_height(row: &[Control]) -> f32 {
    match row.first() {
        Some(Control::PaneWidgetVisibility(_)) => PANE_WIDGET_HEADING_HEIGHT,
        Some(control) if control.widget_appearance_group().is_some() => {
            APPEARANCE_CHOICE_HEADING_HEIGHT
        }
        _ => 0.,
    }
}

fn push_row(
    controls: &mut Vec<(Control, Rect)>,
    row: &[Control],
    x: f32,
    y: f32,
    width: f32,
    unit: f32,
) {
    use Control::*;
    if let [DiagnosticRefresh, DiagnosticCopy] = row {
        let size = 36. * unit;
        controls.push((DiagnosticRefresh, Rect::new(x, y, size, size)));
        controls.push((DiagnosticCopy, Rect::new(x + 43. * unit, y, size, size)));
        return;
    }
    let element_actions = matches!(
        row.first().map(|control| control.element_base()),
        Some(CustomElementEarlier)
    );
    let card_actions = element_actions && row[0].element_card_index().is_some();
    let width = if card_actions {
        width.min(374. * unit)
    } else {
        width
    };
    let count = row.len() as f32;
    let appearance_choice = row
        .first()
        .and_then(|control| control.widget_appearance_group())
        .is_some();
    let compact_choice = appearance_choice || matches!(row.first(), Some(SelectAssignment(_)));
    let gap = if compact_choice { 4. } else { 7. } * unit;
    let height = if compact_choice {
        BUTTON_HEIGHT
    } else {
        ROW_CONTROL_SLOT
    } * unit;
    let available = width - (count - 1.) * gap;
    let launch_width = 132. * unit;
    let (fixed_control, fixed_width) = if row.contains(&ForwardOutput) && row.contains(&Cancel) {
        (Some(Cancel), crate::layout::BUTTON_HEIGHT * unit)
    } else if matches!(row, [CustomElementTarget, GoToWidgetElement]) {
        (Some(GoToWidgetElement), 80. * unit)
    } else if matches!(row, [CustomElementPosition, ToggleAllWidgetElements]) {
        (Some(ToggleAllWidgetElements), 192. * unit)
    } else if matches!(row, [Cancel, Save, Launch]) && available / count < launch_width {
        (Some(Launch), launch_width)
    } else {
        (None, 0.)
    };
    let weights = |control| match control {
        control if Some(control) == fixed_control => 0.,
        Launch if matches!(row, [Cancel, Save, Launch]) => 1.4,
        ForwardOutput if row.len() == 4 => 1.6,
        ForwardOutput if row.len() == 2 => 1.3,
        ForwardOutput if row.contains(&RerunOutput) => 1.8,
        CustomBack if row.len() == 3 => 1.2,
        CustomPreview if row.len() == 3 => 1.07,
        CustomSave if row.len() == 3 => 0.93,
        CustomTemplate if row.len() == 3 => 2.5,
        CustomPin if row.contains(&CustomTemplate) => 1.3,
        control if element_actions && control.element_base() == CustomElementLater => 1.15,
        control if element_actions && control.element_base() == CustomElementRemove => 1.5,
        _ => 1.,
    };
    let total = row.iter().copied().map(weights).sum::<f32>();
    let mut left = x;
    for &control in row {
        let part = if Some(control) == fixed_control {
            fixed_width
        } else {
            (available - fixed_width) * weights(control) / total
        };
        controls.push((control, Rect::new(left, y, part, height)));
        left += part + gap;
    }
}
