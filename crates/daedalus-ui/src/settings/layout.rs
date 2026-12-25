mod navigation;
mod phases;
mod standalone_output;

use phases::{BodyRows, FrameRects, ScrollWindow, StackingFlags};

use super::reading_text::OUTPUT_ROW;
use super::{Control, PaneWidgetGroup, SettingsDialog, WidgetAppearanceGroup};
use crate::geometry::{BUTTON_HEIGHT, Rect};
use crate::layout::footer::WidgetFooterPreview;
use daedalus_proto::StatusLevel;
use daedalus_proto::workbench::{WidgetDisplay, WidgetResult};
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
const REPORT_GAP: f32 = 6.;
const SCROLL_GUTTER: f32 = 10.;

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
        self.scroll_offsets
            .as_ref()
            .map_or(row as f32 / max as f32, |offsets| {
                offsets[row] / offsets[max]
            })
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
        let rows = self.layout_rows(modal, dpi);
        let metrics = self.metrics(modal, dpi, &rows);
        let frame = self.frame_rects(&metrics);
        let stacking = StackingFlags::new(self, &metrics, &frame);
        let (content, mut live_widget_preview) = self.body_content(&metrics, &frame, &stacking);
        let body = self.measure_body_rows(&content, &metrics, &frame, live_widget_preview.as_ref());
        let window = self.scroll_window(&body, &metrics, frame.available);
        let placed = self.place_controls(
            &metrics,
            &frame,
            &stacking,
            &body,
            &window,
            &mut live_widget_preview,
        );
        let unit = metrics.unit;
        let FrameRects {
            title,
            content_left,
            width,
            section,
            guidance,
            preview,
            top,
            footer_top,
            available,
            ..
        } = frame;
        let ScrollWindow {
            total,
            max_first_row,
            first_row,
            end_row,
            partial_json_field,
        } = window;
        let BodyRows {
            rows: body_rows,
            offsets,
        } = body;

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
            navigation: placed.rail.unwrap_or_else(|| {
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
                if metrics.show_footer_hint {
                    29. * unit
                } else {
                    0.
                },
            ),
            rail: placed.rail,
            preview: preview.map(|mut preview| {
                if max_first_row > 0 {
                    preview.width -= SCROLL_GUTTER * unit;
                }
                preview
            }),
            live_widget_preview: live_widget_preview.filter(|_| placed.preview_visible),
            report_readings: placed.report_readings,
            output_readings: placed.output_readings,
            scrollbar,
            controls: placed.controls,
            field_captions: placed.field_captions,
            pane_widget_groups: placed.pane_widget_groups,
            widget_appearance_groups: placed.widget_appearance_groups,
            element_cards: placed.element_cards,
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
                || (self.custom.sharing.active && !self.custom.import_lines().is_empty())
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
        (Some(Cancel), crate::geometry::BUTTON_HEIGHT * unit)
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
