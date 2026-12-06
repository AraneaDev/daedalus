use crate::geometry::{BUTTON_HEIGHT, MODAL_HEADER_INSET, Rect};
use crate::settings::Control;

const WIDE_WIDTH: f32 = 720.;
const RAIL_WIDTH: f32 = 186.;
const RAIL_PADDING: f32 = 9.;
const RAIL_GAP: f32 = 6.;
const COMPACT_GAP: f32 = 8.;
const COMPACT_MIN_COLUMN_WIDTH: f32 = 122.;
const BOARD_SHORTCUT_GAP: f32 = 8.;
const CONTENT_GAP: f32 = 18.;
const SCOPE_HEADING_HEIGHT: f32 = 20.;

pub(super) struct SettingsNavigation<'a> {
    controls: &'a [Control],
    wide: bool,
    columns: usize,
}

impl<'a> SettingsNavigation<'a> {
    pub(super) fn uses_rail(width: f32) -> bool {
        width >= WIDE_WIDTH
    }

    pub(super) fn new(width: f32, controls: &'a [Control]) -> Self {
        let available = width - 2. * MODAL_HEADER_INSET;
        let columns =
            ((available + COMPACT_GAP) / (COMPACT_MIN_COLUMN_WIDTH + COMPACT_GAP)).floor() as usize;
        Self {
            controls,
            wide: Self::uses_rail(width),
            columns: columns.max(2).min(controls.len().max(1)),
        }
    }

    pub(super) fn content_inset(&self) -> Option<f32> {
        self.wide
            .then_some(MODAL_HEADER_INSET + RAIL_WIDTH + CONTENT_GAP)
    }

    fn placements(&self) -> (Vec<(Control, usize, f32)>, f32) {
        let mut controls = Vec::with_capacity(self.controls.len());
        let mut y = 0.;
        let mut column = 0;
        for &control in self.controls {
            let heading = control.settings_scope_heading().is_some();
            if self.wide {
                if control == Control::AgentDispatch {
                    y += BOARD_SHORTCUT_GAP;
                }
                controls.push((control, 0, y));
                y += if heading {
                    SCOPE_HEADING_HEIGHT
                } else {
                    BUTTON_HEIGHT
                };
                y += RAIL_GAP;
            } else if !heading && !matches!(control, Control::StatusPage | Control::SharingPage) {
                controls.push((control, column, y));
                column += 1;
                if column == self.columns {
                    y += BUTTON_HEIGHT + COMPACT_GAP;
                    column = 0;
                }
            }
        }
        if !self.wide && column != 0 {
            y += BUTTON_HEIGHT + COMPACT_GAP;
        }
        (controls, y)
    }

    pub(super) fn section_top(&self) -> f32 {
        if self.wide {
            10.
        } else {
            MODAL_HEADER_INSET + self.placements().1
        }
    }

    pub(super) fn min_height(&self) -> f32 {
        if !self.wide {
            return 0.;
        }
        let (_, height) = self.placements();
        2. * MODAL_HEADER_INSET + 2. * RAIL_PADDING + (height - RAIL_GAP).max(0.)
    }

    pub(super) fn append_controls(
        &self,
        output: &mut Vec<(Control, Rect)>,
        modal: Rect,
        unit: f32,
    ) -> Option<Rect> {
        let inset = MODAL_HEADER_INSET * unit;
        let top = modal.y + MODAL_HEADER_INSET * unit;
        let (controls, _) = self.placements();
        if self.wide {
            let rail = Rect::new(
                modal.x + inset,
                top,
                RAIL_WIDTH * unit,
                modal.bottom() - top - inset,
            );
            output.extend(controls.into_iter().map(|(control, _, offset)| {
                let height = if control.settings_scope_heading().is_some() {
                    SCOPE_HEADING_HEIGHT
                } else {
                    BUTTON_HEIGHT
                };
                (
                    control,
                    Rect::new(
                        rail.x + RAIL_PADDING * unit,
                        rail.y + (RAIL_PADDING + offset) * unit,
                        (RAIL_WIDTH - 2. * RAIL_PADDING) * unit,
                        height * unit,
                    ),
                )
            }));
            Some(rail)
        } else {
            let gap = COMPACT_GAP * unit;
            let available_width = (modal.width - 2. * inset).max(0.);
            let width = ((available_width - self.columns.saturating_sub(1) as f32 * gap)
                / self.columns as f32)
                .max(0.);
            output.extend(controls.into_iter().map(|(control, column, offset)| {
                let x = modal.x + inset + column as f32 * (width + gap);
                (
                    control,
                    Rect::new(x, top + offset * unit, width, BUTTON_HEIGHT * unit),
                )
            }));
            None
        }
    }
}
