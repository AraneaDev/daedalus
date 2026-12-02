use super::{ACTIONS, Control, FIELDS, WorkspaceForm};
use crate::layout::Rect;

/// Logical height of the new-project form without the recent list.
const FORM_HEIGHT: f32 = 236.0;
/// Logical heights of the recent list: its heading band, each row, and the gap below it.
const RECENT_HEADING: f32 = 40.0;
const RECENT_ROW: f32 = 34.0;
const RECENT_GAP: f32 = 6.0;
const ACTION_ROW_TOP: f32 = 0.77;

fn region(area: Rect, x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::new(
        area.x + x * area.width,
        area.y + y * area.height,
        w * area.width,
        h * area.height,
    )
}

impl WorkspaceForm {
    fn recent_height(&self) -> f32 {
        if self.recent().is_empty() {
            0.0
        } else {
            RECENT_HEADING + RECENT_ROW * self.recent().len() as f32 + RECENT_GAP
        }
    }

    pub fn modal_rect(&self, w: f32, h: f32, dpi: f32) -> Rect {
        let width = (w - 16.0 * dpi).max(1.0).min(520.0 * dpi);
        let height = (h - 16.0 * dpi)
            .max(1.0)
            .min((FORM_HEIGHT + self.recent_height()) * dpi);
        Rect::new((w - width) / 2.0, (h - height) / 2.0, width, height)
    }

    /// The shared height for the title, fields and footer before inserting recent projects.
    pub fn form_area(&self, modal: Rect) -> Rect {
        let height = modal.height * FORM_HEIGHT / (FORM_HEIGHT + self.recent_height());
        Rect::new(modal.x, modal.y, modal.width, height)
    }

    pub fn title_rect(&self, modal: Rect) -> Rect {
        region(self.form_area(modal), 0.04, 0.02, 0.92, 0.17)
    }

    /// The band that holds the "Recent projects" heading, when the list is shown.
    pub fn recent_heading(&self, modal: Rect) -> Option<Rect> {
        (!self.recent().is_empty()).then(|| {
            let form = self.form_area(modal);
            region(
                form,
                0.04,
                ACTION_ROW_TOP,
                0.92,
                RECENT_HEADING / FORM_HEIGHT,
            )
        })
    }

    pub fn controls(&self, modal: Rect) -> Vec<(Control, Rect)> {
        let form = self.form_area(modal);
        let unit = form.height / FORM_HEIGHT;
        let footer_offset = modal.height - form.height;
        let recent_top = form.y + ACTION_ROW_TOP * form.height;
        let fields = FIELDS.into_iter().zip([
            region(form, 0.04, 0.21, 0.92, 0.18),
            region(form, 0.04, 0.40, 0.92, 0.18),
        ]);
        let rows = (0..self.recent().len()).map(|i| {
            let top = RECENT_HEADING + RECENT_ROW * i as f32 + 2.0;
            (
                Control::Recent(i),
                Rect::new(
                    modal.x + 0.04 * modal.width,
                    recent_top + top * unit,
                    0.92 * modal.width,
                    (RECENT_ROW - 4.0) * unit,
                ),
            )
        });
        let footer = Rect {
            y: form.y + footer_offset,
            ..form
        };
        let actions = ACTIONS.into_iter().zip([
            region(footer, 0.04, ACTION_ROW_TOP, 0.18, 0.17),
            region(footer, 0.25, ACTION_ROW_TOP, 0.27, 0.17),
            region(footer, 0.55, ACTION_ROW_TOP, 0.41, 0.17),
        ]);
        fields.chain(rows).chain(actions).collect()
    }
}
