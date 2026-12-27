use super::{
    BUTTON_HEIGHT, FIELD_HEIGHT, MODAL_HEADER_HEIGHT, Rect, modal_header_action,
    overlays::sanitize_scale,
};
#[cfg(test)]
use crate::agent_preset::AgentPreset;
use crate::state::{AppState, CommandGroup};

const PICKER_MODAL_LOGICAL_WIDTH: f32 = 380.0;
const PICKER_HINT_HEADER_HEIGHT: f32 = MODAL_HEADER_HEIGHT + 24.;
const PICKER_ITEM_LOGICAL_GAP: f32 = 4.0;
const PICKER_PAD_LOGICAL: f32 = 12.0;

const COMMAND_TITLE_HEIGHT: f32 = 32.;
const PICKER_SEARCH_HEADER_HEIGHT: f32 = COMMAND_TITLE_HEIGHT + FIELD_HEIGHT + 4.;

#[derive(Clone, Copy)]
pub enum PickerRow {
    Choice(usize),
    Group(CommandGroup),
}

/// Layout shared by painting, pointer hit testing and accessibility for choice dialogs.
pub struct ChoicePickerLayout {
    pub modal: Rect,
    pub visible: std::ops::Range<usize>,
    pub(crate) unit: f32,
    header: f32,
    device_scale: f32,
    has_query: bool,
    command_rows: Vec<PickerRow>,
}

impl ChoicePickerLayout {
    pub fn row(&self, index: usize) -> Rect {
        picker_row(self.modal, index, self.unit, self.header)
    }

    pub fn visible_rows(&self) -> impl Iterator<Item = (Rect, PickerRow)> + '_ {
        self.visible.clone().enumerate().map(|(row, index)| {
            let item = self
                .command_rows
                .get(index)
                .copied()
                .unwrap_or(PickerRow::Choice(index));
            (self.row(row), item)
        })
    }

    pub fn choice_rect(&self, index: usize) -> Option<Rect> {
        self.visible_rows().find_map(|(rect, row)| {
            matches!(row, PickerRow::Choice(choice) if choice == index).then_some(rect)
        })
    }

    pub(crate) fn title(&self) -> Rect {
        let height = if self.has_query {
            COMMAND_TITLE_HEIGHT
        } else {
            MODAL_HEADER_HEIGHT
        };
        Rect {
            height: height * self.unit,
            ..self.modal
        }
    }

    pub fn close(&self) -> Rect {
        modal_header_action(self.title(), self.device_scale)
    }

    pub fn query(&self) -> Rect {
        query_rect(self.modal, self.unit)
    }

    pub(crate) fn divider_height(&self) -> f32 {
        if self.has_query {
            (self.header - 1.) * self.unit
        } else {
            self.title().height
        }
    }
}

pub fn choice_picker_layout(
    window_w: f32,
    window_h: f32,
    scale: f32,
    count: usize,
    selected: usize,
    has_query: bool,
) -> ChoicePickerLayout {
    let scale = sanitize_scale(scale);
    let header = if has_query {
        PICKER_SEARCH_HEADER_HEIGHT
    } else {
        PICKER_HINT_HEADER_HEIGHT
    };
    let available =
        (window_h / scale - 24. - header - PICKER_PAD_LOGICAL + PICKER_ITEM_LOGICAL_GAP).max(0.);
    let rows = ((available / picker_row_stride(1.)) as usize)
        .max(1)
        .min(count.max(1));
    let start = (selected.min(count.saturating_sub(1)) + 1).saturating_sub(rows);
    let needed = header
        + rows as f32 * BUTTON_HEIGHT
        + rows.saturating_sub(1) as f32 * PICKER_ITEM_LOGICAL_GAP
        + PICKER_PAD_LOGICAL;
    let fitted = scale.min(window_h.max(0.) / (header + BUTTON_HEIGHT + PICKER_PAD_LOGICAL));
    let width = (PICKER_MODAL_LOGICAL_WIDTH * fitted)
        .min((window_w - 24. * fitted).max(120.))
        .min(window_w.max(0.));
    let height = (needed * fitted).min(window_h.max(0.));
    let modal = Rect::new(
        (window_w - width) / 2.,
        (window_h - height) / 2.,
        width,
        height,
    );
    let unit = picker_scale(modal, scale, header);
    ChoicePickerLayout {
        modal,
        visible: start..(start + rows).min(count),
        unit,
        header,
        device_scale: scale,
        has_query,
        command_rows: Vec::new(),
    }
}

pub fn action_palette_choices_layout(
    width: f32,
    height: f32,
    scale: f32,
    state: &AppState,
) -> ChoicePickerLayout {
    let palette = &state.action_palette;
    if !palette.global {
        let mut layout = choice_picker_layout(
            width,
            height,
            scale,
            state.palette_len(),
            palette.selected_index,
            palette.has_query(),
        );
        if palette.is_files() {
            layout.modal.width = (680. * layout.unit).min(width.max(0.));
            layout.modal.x = (width - layout.modal.width).max(0.);
            layout.modal.y = 0.;
            layout.modal.height = height.max(0.);
        } else if palette.is_plugins() {
            // Leave room for the plugin name after the fingerprint and status.
            layout.modal.width =
                (560. * layout.unit).min((width - 24. * layout.unit).max(layout.modal.width));
            layout.modal.x = (width - layout.modal.width) / 2.;
        }
        return layout;
    }
    let mut rows = Vec::new();
    let mut last_group = None;
    let mut selected_row = 0;
    for (index, command) in palette.commands.iter().enumerate() {
        let group = command.group();
        if !palette.inbox && last_group != Some(group) {
            rows.push(PickerRow::Group(group));
            last_group = Some(group);
        }
        if index == palette.selected_index {
            selected_row = rows.len();
        }
        rows.push(PickerRow::Choice(index));
    }
    let mut layout = choice_picker_layout(width, height, scale, rows.len(), selected_row, true);
    layout.command_rows = rows;
    layout
}

#[cfg(test)]
pub fn picker_modal_rect(width: f32, height: f32, scale: f32) -> Rect {
    preset_picker_layout(width, height, scale, 0).0
}

pub fn action_palette_layout(
    width: f32,
    height: f32,
    scale: f32,
    count: usize,
    selected: usize,
) -> (Rect, std::ops::Range<usize>) {
    let layout = choice_picker_layout(width, height, scale, count, selected, false);
    (layout.modal, layout.visible)
}

#[cfg(test)]
pub fn preset_picker_layout(
    width: f32,
    height: f32,
    scale: f32,
    selected: usize,
) -> (Rect, std::ops::Range<usize>) {
    action_palette_layout(width, height, scale, AgentPreset::ALL.len(), selected)
}

pub fn picker_row_stride(scale: f32) -> f32 {
    (BUTTON_HEIGHT + PICKER_ITEM_LOGICAL_GAP) * sanitize_scale(scale)
}

fn picker_content_scale(modal: Rect, scale: f32) -> f32 {
    picker_scale(modal, scale, PICKER_HINT_HEADER_HEIGHT)
}

fn picker_scale(modal: Rect, scale: f32, header: f32) -> f32 {
    sanitize_scale(scale)
        .min(modal.height / (header + BUTTON_HEIGHT + PICKER_PAD_LOGICAL))
        .min(modal.width / 120.)
}

pub fn picker_item_rect(modal: Rect, index: usize, scale: f32) -> Rect {
    picker_row(
        modal,
        index,
        picker_content_scale(modal, scale),
        PICKER_HINT_HEADER_HEIGHT,
    )
}

fn picker_row(modal: Rect, index: usize, unit: f32, header: f32) -> Rect {
    let pad = PICKER_PAD_LOGICAL * unit;
    let y = modal.y + (header + (BUTTON_HEIGHT + PICKER_ITEM_LOGICAL_GAP) * index as f32) * unit;
    Rect::new(
        modal.x + pad,
        y,
        (modal.width - 2. * pad).max(0.),
        BUTTON_HEIGHT * unit,
    )
}

fn query_rect(modal: Rect, unit: f32) -> Rect {
    let pad = PICKER_PAD_LOGICAL * unit;
    Rect::new(
        modal.x + pad,
        modal.y + (COMMAND_TITLE_HEIGHT + 1.) * unit,
        (modal.width - 2. * pad).max(0.),
        FIELD_HEIGHT * unit,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chooser_rows_and_command_search_follow_workbench_control_sizes() {
        let layout = choice_picker_layout(1000., 700., 1., 10, 0, true);
        assert_eq!(layout.row(0).height, BUTTON_HEIGHT);
        assert_eq!(layout.close().height, BUTTON_HEIGHT);
        assert_eq!(layout.query().height, FIELD_HEIGHT);
        assert!(layout.close().bottom() < layout.query().y);
        assert!(layout.query().bottom() < layout.row(0).y);
    }

    #[test]
    fn chooser_keeps_an_interactive_row_inside_a_very_short_viewport() {
        let (width, height, scale) = (300., 96., 2.);
        for (modal, visible) in [
            preset_picker_layout(width, height, scale, 3),
            action_palette_layout(width, height, scale, 50, 49),
        ] {
            let row = picker_item_rect(modal, 0, scale);
            assert_eq!(visible.len(), 1);
            assert!(modal.bottom() <= height && modal.right() <= width);
            assert!(row.height >= 24. && row.bottom() <= height && row.right() <= width);
        }
    }

    #[test]
    fn action_palette_scrolls_last_action_into_view_at_high_dpi() {
        let (modal, visible) = action_palette_layout(1280.0, 720.0, 2.0, 32, 31);
        assert!(visible.start > 0);
        assert_eq!(visible.end, 32);
        assert!(picker_item_rect(modal, visible.len() - 1, 2.0).bottom() <= modal.bottom());
        assert!(modal.bottom() <= 720.0);
        assert!(action_palette_layout(1280.0, 720.0, 2.0, 0, 0).1.is_empty());
    }

    #[test]
    fn picker_modal_geometry_is_centered_and_items_fit_inside() {
        let modal = picker_modal_rect(1280.0, 720.0, 1.0);
        assert!((modal.x + modal.width * 0.5 - 640.0).abs() < 1e-3);
        assert!((modal.y + modal.height * 0.5 - 360.0).abs() < 1e-3);
        for idx in 0..AgentPreset::ALL.len() {
            let item = picker_item_rect(modal, idx, 1.0);
            assert!(item.x >= modal.x && item.right() <= modal.right());
            assert!(item.y >= modal.y && item.bottom() <= modal.bottom());
        }
    }

    #[test]
    fn short_preset_picker_keeps_each_selection_visible_and_clickable() {
        for scale in [1.0, 2.0] {
            for selected in 0..AgentPreset::ALL.len() {
                let (modal, visible) =
                    preset_picker_layout(320.0 * scale, 144.0 * scale, scale, selected);
                assert!(modal.bottom() <= 144.0 * scale);
                let row = picker_item_rect(modal, selected - visible.start, scale);
                assert!(visible.contains(&selected) && row.bottom() <= modal.bottom());
                let clicked = visible.enumerate().find(|(i, _)| {
                    picker_item_rect(modal, *i, scale).contains(row.x + 1.0, row.y + 1.0)
                });
                assert_eq!(clicked.map(|(_, index)| index), Some(selected));
            }
        }
    }
}
