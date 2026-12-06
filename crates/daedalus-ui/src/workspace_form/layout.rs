use super::{ACTIONS, Control, FIELDS, WorkspaceForm};
use crate::geometry::{
    Rect, SCROLLBAR_GUTTER, button_in, field_in, relative_rect, vertical_scrollbar,
};

/// Logical height of the new-project form without the recent list.
const FORM_HEIGHT: f32 = 236.0;
/// Logical heights of the recent list: its heading band, each row, and the gap below it.
const RECENT_HEADING: f32 = 40.0;
const RECENT_FEEDBACK: f32 = 34.0;
const RECENT_RETRY_SPAN: f32 = 86.0;
const RECENT_ROW: f32 = 34.0;
const VISIBLE_RECENT_ROWS: usize = 5;
const RECENT_GAP: f32 = 6.0;
const ACTION_ROW_TOP: f32 = 0.77;

impl WorkspaceForm {
    fn visible_recent_count(&self) -> usize {
        self.recent().len().min(VISIBLE_RECENT_ROWS)
    }

    fn max_recent_scroll(&self) -> usize {
        self.recent().len() - self.visible_recent_count()
    }

    pub fn scroll_recent(&mut self, rows: isize) -> bool {
        let start = self
            .recent_scroll
            .saturating_add_signed(rows)
            .min(self.max_recent_scroll());
        let changed = self.recent_scroll != start;
        self.recent_scroll = start;
        changed
    }

    pub fn scroll_recent_to_fraction(&mut self, fraction: f32) {
        self.recent_scroll =
            (fraction.clamp(0., 1.) * self.max_recent_scroll() as f32).round() as usize;
    }

    pub fn reveal_recent(&mut self, index: usize) {
        if index >= self.recent().len() {
            return;
        }
        self.recent_scroll = self.recent_scroll.clamp(
            (index + 1).saturating_sub(self.visible_recent_count()),
            index,
        );
    }

    pub fn recent_row_height(&self, modal: Rect) -> f32 {
        RECENT_ROW * self.form_area(modal).height / FORM_HEIGHT
    }

    pub fn recent_viewport(&self, modal: Rect) -> Option<Rect> {
        if self.recent().is_empty() {
            return None;
        }
        let heading = self.recent_heading(modal)?;
        let top = self
            .recent_feedback(modal)
            .map_or(heading.bottom(), |feedback| feedback.bottom());
        Some(Rect::new(
            heading.x,
            top,
            heading.width,
            self.recent_row_height(modal) * self.visible_recent_count() as f32,
        ))
    }

    pub fn recent_scrollbar(&self, modal: Rect) -> Option<(Rect, Rect)> {
        let max = self.max_recent_scroll();
        if max == 0 {
            return None;
        }
        let viewport = self.recent_viewport(modal)?;
        Some(vertical_scrollbar(
            viewport,
            self.form_area(modal).height / FORM_HEIGHT,
            self.recent_row_height(modal) * self.recent().len() as f32,
            self.recent_scroll as f32 / max as f32,
        ))
    }

    pub fn recent_scrollbar_hit(&self, modal: Rect, x: f32, y: f32) -> bool {
        let gutter = SCROLLBAR_GUTTER * self.form_area(modal).height / FORM_HEIGHT;
        self.max_recent_scroll() > 0
            && self
                .recent_viewport(modal)
                .is_some_and(|viewport| viewport.contains(x, y) && x >= viewport.right() - gutter)
    }

    fn recent_height(&self) -> f32 {
        let feedback = if self.recent_message().is_some() {
            RECENT_FEEDBACK
        } else {
            0.0
        };
        if self.recent().is_empty() && feedback == 0.0 {
            0.0
        } else {
            RECENT_HEADING + feedback + RECENT_ROW * self.visible_recent_count() as f32 + RECENT_GAP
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
        let form = self.form_area(modal);
        Rect {
            height: crate::geometry::MODAL_HEADER_HEIGHT * form.height / FORM_HEIGHT,
            ..modal
        }
    }

    /// The band that holds the "Recent projects" heading, when the list is shown.
    pub fn recent_heading(&self, modal: Rect) -> Option<Rect> {
        (self.recent_height() > 0.0).then(|| {
            let form = self.form_area(modal);
            relative_rect(
                form,
                0.04,
                ACTION_ROW_TOP,
                0.92,
                RECENT_HEADING / FORM_HEIGHT,
            )
        })
    }

    pub fn recent_feedback(&self, modal: Rect) -> Option<Rect> {
        self.recent_message()?;
        let heading = self.recent_heading(modal)?;
        let unit = self.form_area(modal).height / FORM_HEIGHT;
        let action = if self.recent_failed() {
            (RECENT_RETRY_SPAN * unit).min(heading.width / 2.)
        } else {
            0.
        };
        Some(Rect::new(
            heading.x,
            heading.bottom(),
            heading.width - action,
            RECENT_FEEDBACK * unit,
        ))
    }

    pub fn controls(&self, modal: Rect) -> Vec<(Control, Rect)> {
        let form = self.form_area(modal);
        let unit = form.height / FORM_HEIGHT;
        let footer_offset = modal.height - form.height;
        let fields = FIELDS.into_iter().zip([
            relative_rect(form, 0.04, 0.21, 0.92, 0.18),
            relative_rect(form, 0.04, 0.40, 0.92, 0.18),
        ]);
        let retry = self
            .recent_feedback(modal)
            .filter(|_| self.recent_failed())
            .zip(self.recent_heading(modal))
            .map(|(feedback, heading)| {
                let slot = Rect::new(
                    feedback.right(),
                    feedback.y,
                    heading.right() - feedback.right(),
                    feedback.height,
                );
                (Control::RetryRecent, slot)
            });
        let viewport = self.recent_viewport(modal);
        let gutter = if self.max_recent_scroll() > 0 {
            SCROLLBAR_GUTTER * unit
        } else {
            0.
        };
        let rows = viewport.into_iter().flat_map(|viewport| {
            (0..self.visible_recent_count()).map(move |visible| {
                (
                    Control::Recent(self.recent_scroll + visible),
                    Rect::new(
                        viewport.x,
                        viewport.y + RECENT_ROW * visible as f32 * unit,
                        (viewport.width - gutter).max(0.),
                        RECENT_ROW * unit,
                    ),
                )
            })
        });
        let footer = Rect {
            y: form.y + footer_offset,
            ..form
        };
        let actions = ACTIONS.into_iter().zip([
            relative_rect(footer, 0.04, ACTION_ROW_TOP, 0.18, 0.17),
            relative_rect(footer, 0.25, ACTION_ROW_TOP, 0.27, 0.17),
            relative_rect(footer, 0.55, ACTION_ROW_TOP, 0.41, 0.17),
        ]);
        fields
            .map(|(control, slot)| (control, field_in(slot, unit)))
            .chain(
                retry
                    .into_iter()
                    .chain(rows)
                    .chain(actions)
                    .map(|(control, slot)| (control, button_in(slot, unit))),
            )
            .collect()
    }
}
