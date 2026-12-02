use crate::layout::{BUTTON_HEIGHT, MODAL_HEADER_INSET, Rect};
use crate::settings::Control;

const WIDE_WIDTH: f32 = 720.;
const RAIL_WIDTH: f32 = 186.;
const RAIL_PADDING: f32 = 9.;
const RAIL_GAP: f32 = 6.;
const COMPACT_GAP: f32 = 8.;
const COMPACT_MIN_COLUMN_WIDTH: f32 = 122.;
const BOARD_SHORTCUT_GAP: f32 = 8.;
const CONTENT_GAP: f32 = 18.;

pub(super) struct SettingsNavigation<'a> {
    header: f32,
    controls: &'a [Control],
    wide: bool,
    columns: usize,
}

impl<'a> SettingsNavigation<'a> {
    pub(super) fn new(width: f32, header: f32, controls: &'a [Control]) -> Self {
        let available = width - 2. * MODAL_HEADER_INSET;
        let columns =
            ((available + COMPACT_GAP) / (COMPACT_MIN_COLUMN_WIDTH + COMPACT_GAP)).floor() as usize;
        Self {
            header,
            controls,
            wide: width >= WIDE_WIDTH,
            columns: columns.max(2).min(controls.len().max(1)),
        }
    }

    pub(super) fn content_inset(&self) -> Option<f32> {
        self.wide
            .then_some(MODAL_HEADER_INSET + RAIL_WIDTH + CONTENT_GAP)
    }

    pub(super) fn section_top(&self) -> f32 {
        if self.wide {
            self.header + 10.
        } else {
            self.top()
                + self.controls.len().div_ceil(self.columns) as f32 * (BUTTON_HEIGHT + COMPACT_GAP)
        }
    }

    pub(super) fn min_height(&self) -> f32 {
        if !self.wide {
            return 0.;
        }
        let count = self.controls.len();
        self.top()
            + MODAL_HEADER_INSET
            + 2. * RAIL_PADDING
            + count as f32 * BUTTON_HEIGHT
            + count.saturating_sub(1) as f32 * RAIL_GAP
            + if self.controls.contains(&Control::AgentDispatch) {
                BOARD_SHORTCUT_GAP
            } else {
                0.
            }
    }

    pub(super) fn append_controls(
        &self,
        output: &mut Vec<(Control, Rect)>,
        modal: Rect,
        unit: f32,
    ) -> Option<Rect> {
        let inset = MODAL_HEADER_INSET * unit;
        let top = modal.y + self.top() * unit;
        if self.wide {
            let rail = Rect::new(
                modal.x + inset,
                top,
                RAIL_WIDTH * unit,
                modal.bottom() - top - inset,
            );
            output.extend(self.controls.iter().enumerate().map(|(index, &control)| {
                let extra = if control == Control::AgentDispatch {
                    BOARD_SHORTCUT_GAP
                } else {
                    0.
                };
                let y = rail.y
                    + (RAIL_PADDING + index as f32 * (BUTTON_HEIGHT + RAIL_GAP) + extra) * unit;
                let x = rail.x + RAIL_PADDING * unit;
                (
                    control,
                    Rect::new(
                        x,
                        y,
                        (RAIL_WIDTH - 2. * RAIL_PADDING) * unit,
                        BUTTON_HEIGHT * unit,
                    ),
                )
            }));
            Some(rail)
        } else {
            let gap = COMPACT_GAP * unit;
            let width = ((modal.width - 2. * inset - self.columns.saturating_sub(1) as f32 * gap)
                / self.columns as f32)
                .max(0.);
            output.extend(self.controls.iter().enumerate().map(|(index, &control)| {
                let x = modal.x + inset + (index % self.columns) as f32 * (width + gap);
                let y = top + (index / self.columns) as f32 * (BUTTON_HEIGHT * unit + gap);
                (control, Rect::new(x, y, width, BUTTON_HEIGHT * unit))
            }));
            None
        }
    }

    fn top(&self) -> f32 {
        self.header + MODAL_HEADER_INSET
    }
}
