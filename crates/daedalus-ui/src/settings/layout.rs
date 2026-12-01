use super::{Control, SettingsDialog};
use crate::layout::Rect;
use daedalus_proto::StatusLevel;
use daedalus_proto::workbench::{WidgetDisplay, WidgetResult};

const MAX_WIDTH: f32 = 940.;
const MAX_HEIGHT: f32 = 710.;
const WIDE_WIDTH: f32 = 720.;
const COMPACT_NAV_WIDTH: f32 = 560.;
const MARGIN: f32 = 18.;
const NAV_WIDTH: f32 = 186.;
const HEADER: f32 = 54.;
const SECTION_TITLE: f32 = 34.;
const GUIDANCE: f32 = 36.;
const ROW: f32 = 42.;
const FOOTER: f32 = 83.;
const PREVIEW: f32 = 50.;
const OUTPUT_HEADER: f32 = 44.;
const OUTPUT_ROW: f32 = 24.;
const OUTPUT_FOOTER: f32 = 64.;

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
    pub scrollbar: Option<(Rect, Rect)>,
    pub controls: Vec<(Control, Rect)>,
    pub(super) first_row: usize,
    pub(super) max_first_row: usize,
}

pub(crate) struct AppearanceSample {
    pub label: Rect,
    pub bounds: Rect,
    pub display: WidgetDisplay,
    pub result: WidgetResult,
}

impl SettingsDialog {
    pub fn modal_rect(&self, w: f32, h: f32, dpi: f32) -> Rect {
        let width = (w - 24. * dpi).max(1.).min(MAX_WIDTH * dpi);
        let preferred_height = if self.is_standalone_output() {
            let rows = self.detail_line_count().min(self.detail_page_size());
            (OUTPUT_HEADER + 46. + rows as f32 * OUTPUT_ROW + OUTPUT_FOOTER).clamp(220., MAX_HEIGHT)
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
        let widget_editor = self.widget_editor_page().is_some();
        let header = if widget_editor { 38. } else { HEADER };
        let has_navigation = !self.is_standalone_output();
        let wide = has_navigation && modal.width >= WIDE_WIDTH * dpi;
        let compact_nav = !wide && modal.width < COMPACT_NAV_WIDTH * dpi;
        let rows = self.rows();
        let (navigation, content) = rows.split_first().expect("settings navigation");
        let section_y = header
            + if wide || !has_navigation {
                10.
            } else if compact_nav {
                navigation.len().div_ceil(2) as f32 * ROW + 12.
            } else {
                ROW + 12.
            };
        let preview_height = if self.show_appearance_preview() {
            PREVIEW
        } else {
            0.
        };
        // Scroll at the normal UI scale. Shrink only when the viewport is too
        // small to fit one complete row alongside the navigation and actions.
        let min_height = section_y + SECTION_TITLE + GUIDANCE + 10. + preview_height + FOOTER + ROW;
        let unit = dpi.min(modal.height / min_height).min(modal.width / 320.);
        let (actions, content) = content.split_last().expect("settings actions");
        let title = Rect::new(
            modal.x + MARGIN * unit,
            modal.y,
            modal.width - 2. * MARGIN * unit,
            header * unit,
        );
        let content_left = modal.x
            + if wide {
                (NAV_WIDTH + if widget_editor { 31. } else { 2. * MARGIN }) * unit
            } else {
                MARGIN * unit
            };
        let width = modal.right() - MARGIN * unit - content_left;
        let section = Rect::new(
            content_left,
            modal.y + section_y * unit,
            width,
            SECTION_TITLE * unit,
        );
        let guidance = Rect::new(section.x, section.bottom(), section.width, GUIDANCE * unit);
        let content_top = guidance.bottom() + 10. * unit;
        let preview = self
            .show_appearance_preview()
            .then(|| Rect::new(content_left, content_top, width, 38. * unit));
        let top = content_top + preview.map_or(0., |_| PREVIEW * unit);
        let footer_top = modal.bottom() - FOOTER * unit;

        let page_size = (((footer_top - top) / (ROW * unit)).floor() as usize).max(1);
        let max_first_row = content.len().saturating_sub(page_size);
        let mut first_row = self.first_row.min(max_first_row);
        if let Some(row) = content
            .iter()
            .position(|controls| controls.contains(&self.focus))
        {
            first_row = first_row
                .clamp(row.saturating_sub(page_size - 1), row)
                .min(max_first_row);
        }

        let mut controls = Vec::new();
        let rail_inset = if widget_editor { 13. } else { 9. };
        let rail = wide.then(|| {
            Rect::new(
                modal.x + rail_inset * unit,
                modal.y + (header + rail_inset) * unit,
                NAV_WIDTH * unit,
                modal.height - (header + 2. * rail_inset) * unit,
            )
        });
        if wide {
            let item_start = if widget_editor { 22. } else { MARGIN };
            let item_stride = if widget_editor { 38. } else { ROW };
            let item_height = if widget_editor { 34. } else { 36. };
            let item_width = NAV_WIDTH - 2. * (item_start - rail_inset);
            for (index, &control) in navigation.iter().enumerate() {
                let separation = if control == Control::AgentDispatch {
                    12.
                } else {
                    0.
                };
                controls.push((
                    control,
                    Rect::new(
                        modal.x + item_start * unit,
                        modal.y
                            + (header + item_start + index as f32 * item_stride + separation)
                                * unit,
                        (if widget_editor {
                            item_width
                        } else {
                            NAV_WIDTH - MARGIN * 0.5
                        }) * unit,
                        item_height * unit,
                    ),
                ));
            }
        } else if has_navigation {
            let columns = if compact_nav { 2 } else { navigation.len() };
            for (index, row) in navigation.chunks(columns).enumerate() {
                let gap = 7. * unit;
                let width = (title.width + gap) * row.len() as f32 / columns as f32 - gap;
                push_row(
                    &mut controls,
                    row,
                    title.x,
                    modal.y + (header + 6. + index as f32 * ROW) * unit,
                    width,
                    unit,
                );
            }
        }
        for (index, row) in content.iter().skip(first_row).take(page_size).enumerate() {
            let row_width = if max_first_row > 0 {
                width - 10. * unit
            } else {
                width
            };
            push_row(
                &mut controls,
                row,
                content_left,
                top + index as f32 * ROW * unit,
                row_width,
                unit,
            );
        }
        let actions_width = if widget_editor {
            width.min(400. * unit)
        } else if has_navigation {
            width
        } else {
            width.min(160. * unit)
        };
        push_row(
            &mut controls,
            actions,
            content_left + width - actions_width,
            modal.bottom() - 48. * unit,
            actions_width,
            unit,
        );

        let scrollbar = (max_first_row > 0).then(|| {
            let track = Rect::new(
                modal.right() - (MARGIN + 4.) * unit,
                top,
                3. * unit,
                footer_top - top,
            );
            let thumb_height = track.height * (page_size as f32 / content.len() as f32);
            let thumb_offset =
                (track.height - thumb_height) * (first_row as f32 / max_first_row as f32);
            let thumb = Rect::new(track.x, track.y + thumb_offset, track.width, thumb_height);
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
            hint: Rect::new(content_left, footer_top, width, 29. * unit),
            rail,
            preview,
            scrollbar,
            controls,
            first_row,
            max_first_row,
        }
    }

    pub fn controls(&self, modal: Rect) -> impl Iterator<Item = (Control, Rect)> + use<> {
        self.layout(modal, 1.).controls.into_iter()
    }

    fn output_layout(&self, modal: Rect, dpi: f32) -> SettingsLayout {
        let unit = dpi.min(modal.width / 296.).min(modal.height / 184.);
        let inset = MARGIN * unit;
        let width = modal.width - 2. * inset;
        let x = modal.x + inset;
        let title = Rect::new(x, modal.y, width, OUTPUT_HEADER * unit);
        let summary_height = if self.output_runner.is_none() || !self.position_label().is_empty() {
            28.
        } else {
            0.
        };
        let section = Rect::new(x, title.bottom() + 10. * unit, width, summary_height * unit);
        let guidance_height = if self.custom.action_output {
            0.
        } else {
            30. * unit
        };
        let guidance = Rect::new(x, section.bottom(), width, guidance_height);
        let footer_top = modal.bottom() - OUTPUT_FOOTER * unit;
        let pitch = OUTPUT_ROW * unit;
        let top = guidance.bottom();
        let visible = (((footer_top - top) / pitch).floor() as usize).max(1);
        let rows = self.rows();
        let (actions, rows) = rows[1..].split_last().expect("output actions");
        let max_first_row = rows.len().saturating_sub(visible);
        let first_row = self.first_row.min(max_first_row);
        let scrollbar_width = if max_first_row > 0 { 10. * unit } else { 0. };
        let mut controls = Vec::new();
        for (index, controls_row) in rows.iter().skip(first_row).take(visible).enumerate() {
            let body = Rect::new(
                x,
                top + index as f32 * pitch,
                width - scrollbar_width,
                pitch,
            );
            controls.extend(controls_row.iter().map(|&control| (control, body)));
        }
        let actions_width = width.min(136. * unit * actions.len() as f32);
        push_row(
            &mut controls,
            actions,
            x + width - actions_width,
            modal.bottom() - 46. * unit,
            actions_width,
            unit,
        );
        let scrollbar = (max_first_row > 0).then(|| {
            let track = Rect::new(x + width - 3. * unit, top, 3. * unit, footer_top - top);
            let thumb_height = track.height * visible as f32 / rows.len() as f32;
            let offset = (track.height - thumb_height) * first_row as f32 / max_first_row as f32;
            (
                track,
                Rect::new(track.x, track.y + offset, track.width, thumb_height),
            )
        });
        SettingsLayout {
            modal,
            unit,
            title,
            section,
            guidance,
            navigation: section,
            hint: Rect::new(x, footer_top, width, 18. * unit),
            rail: None,
            preview: None,
            scrollbar,
            controls,
            first_row,
            max_first_row,
        }
    }

    pub fn scroll_at(&mut self, steps: isize, w: f32, h: f32, dpi: f32) {
        let modal = self.modal_rect(w, h, dpi);
        let layout = self.layout(modal, dpi);
        let first_row = layout
            .first_row
            .saturating_add_signed(steps.saturating_neg())
            .min(layout.max_first_row);
        if first_row == layout.first_row {
            return;
        }
        self.first_row = first_row;
        self.revision = self.revision.wrapping_add(1);
        let previous_focus = self.focus;
        self.focus = if self.is_standalone_output() {
            Control::Cancel
        } else {
            self.page_control()
        };
        if self
            .layout(modal, dpi)
            .controls
            .iter()
            .any(|(control, _)| *control == previous_focus)
        {
            self.focus = previous_focus;
        } else {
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
        let label = if draft.widget.name.trim().is_empty() {
            "Ready".into()
        } else {
            draft.widget.name.trim().to_owned()
        };
        let caption_width = (150. * unit).min(area.width * 0.42);
        let available = area.width - caption_width;
        let width = display.appearance.width.map_or(240., f32::from) * unit;
        Some(AppearanceSample {
            label: Rect {
                width: caption_width,
                ..area
            },
            bounds: Rect {
                x: area.x + caption_width,
                y: area.y + 2. * unit,
                width: width.min(available),
                height: area.height - 4. * unit,
            },
            display,
            result: WidgetResult {
                label,
                level: StatusLevel::Ok,
                details: Vec::new(),
                element_values: Default::default(),
            },
        })
    }

    fn show_appearance_preview(&self) -> bool {
        self.is_custom_page()
            && self
                .custom
                .draft
                .as_ref()
                .is_some_and(|draft| draft.editing_appearance)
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
    let count = row.len() as f32;
    let gap = 7. * unit;
    let available = width - (count - 1.) * gap;
    let weights = |control| match control {
        ForwardOutput if row.len() == 4 => 1.6,
        Argument(_) if row.len() == 2 => 4.,
        ServicePreset | RunnerPreset if row.len() == 2 => 3.,
        ServiceWidget | RunnerWidget if row.len() == 2 => 2.,
        CustomBack if row.len() == 3 => 1.2,
        CustomPreview if row.len() == 3 => 1.07,
        CustomSave if row.len() == 3 => 0.93,
        _ => 1.,
    };
    let total = row.iter().copied().map(weights).sum::<f32>();
    let mut left = x;
    for &control in row {
        let part = available * weights(control) / total;
        controls.push((control, Rect::new(left, y, part, 36. * unit)));
        left += part + gap;
    }
}
