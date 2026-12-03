use super::{Control, Rect, SetupReview, region};
use crate::layout::{
    BUTTON_HEIGHT, MODAL_HEADER_INSET, SCROLLBAR_GUTTER, button_in, field_in, vertical_scrollbar,
};

const WIDTH: f32 = 700.;
const HEIGHT: f32 = 500.;
const WINDOW_MARGIN: f32 = 24.;
const COMPACT_WIDTH: f32 = 480.;
const FOOTER_GAP: f32 = 6.;
const MIN_BODY_HEIGHT: f32 = 52.;
const BODY_START: f32 = 0.153;

const FOOTER_ACTIONS: [Control; 4] = [
    Control::Back,
    Control::Cancel,
    Control::Check,
    Control::Open,
];

pub fn modal_rect(w: f32, h: f32, dpi: f32) -> Rect {
    let width = (w - WINDOW_MARGIN * dpi).max(1.).min(WIDTH * dpi);
    let height = (h - WINDOW_MARGIN * dpi).max(1.).min(HEIGHT * dpi);
    Rect::new((w - width) / 2., (h - height) / 2., width, height)
}

fn header_rect(modal: Rect, dpi: f32) -> Rect {
    Rect {
        // Leave enough room for both the context line and the footer in short windows.
        height: (crate::layout::MODAL_HEADER_HEIGHT * dpi).min(modal.height * 0.1),
        ..modal
    }
}

pub struct SetupReviewLayout {
    pub header: Rect,
    pub context: Rect,
    pub body: Rect,
    pub feedback: Rect,
    pub footer: Rect,
    pub compact: bool,
    pub unit: f32,
    pub body_unit: f32,
    pub controls: Vec<(Control, Rect)>,
    pub scrollbar: Option<(Rect, Rect)>,
    body_content: Rect,
    scroll: f32,
    max_scroll: f32,
}

impl SetupReviewLayout {
    pub(crate) fn body_region(&self, x: f32, y: f32, width: f32, height: f32) -> Rect {
        region(self.body_content, x, y, width, height)
    }

    pub fn visible_control(&self, control: Control, rect: Rect) -> Option<Rect> {
        if control.in_body() {
            if rect.x >= self.body.x
                && rect.right() <= self.body.right()
                && rect.y >= self.body.y
                && rect.bottom() <= self.body.bottom()
            {
                Some(rect)
            } else {
                rect.intersection(self.body)
            }
        } else {
            // Pathologically small windows may leave no width for actions.
            (rect.width > 0. && rect.height > 0.).then_some(rect)
        }
    }

    pub fn scrollbar_hit(&self, x: f32, y: f32) -> bool {
        self.scrollbar.is_some()
            && self.body.contains(x, y)
            && x >= self.body.right() - SCROLLBAR_GUTTER * self.unit
    }

    fn footer_actions(&self) -> impl Iterator<Item = (Control, Rect)> {
        let compact = self.compact;
        let gap = FOOTER_GAP * self.unit;
        let height = BUTTON_HEIGHT * self.unit;
        let footer = self.footer;
        let preferred = [66., 76., 151., 148.];
        let available = (footer.width - 3. * gap).max(0.);
        let wide_scale = self.unit.min(available / preferred.iter().sum::<f32>());
        let start = footer.right() - 3. * gap - preferred.iter().sum::<f32>() * wide_scale;
        FOOTER_ACTIONS.into_iter().enumerate().map(move |(i, c)| {
            let rect = if compact {
                let width = (footer.width - gap).max(0.) / 2.;
                Rect::new(
                    footer.x + (i % 2) as f32 * (width + gap),
                    footer.y + (i / 2) as f32 * (height + gap),
                    width,
                    height,
                )
            } else {
                Rect::new(
                    start + preferred[..i].iter().sum::<f32>() * wide_scale + i as f32 * gap,
                    footer.y,
                    preferred[i] * wide_scale,
                    height,
                )
            };
            (c, rect)
        })
    }
}

impl Control {
    pub fn in_body(self) -> bool {
        !FOOTER_ACTIONS.contains(&self)
    }

    pub(crate) fn footer_caption(self, compact: bool) -> Option<&'static str> {
        match (self, compact) {
            (Self::Check, true) => Some("Check"),
            (Self::Open, true) => Some("Open"),
            _ => None,
        }
    }
}

impl SetupReview {
    pub fn ordered_controls(&self) -> Vec<Control> {
        let mut controls = Vec::new();
        for index in 0..3 {
            controls.extend([Control::Command(index), Control::Launch(index)]);
        }
        controls.push(Control::Agent);
        if self.tool().is_some() {
            controls.push(Control::Tool);
            if self.install().is_some() {
                controls.push(Control::Install);
            }
            if self.guide().is_some() {
                controls.push(Control::Guide);
            }
        }
        if self.dependency_install().is_some() {
            controls.push(Control::Dependencies);
        }
        controls.extend(FOOTER_ACTIONS);
        controls
    }

    pub fn layout(&self, modal: Rect, dpi: f32) -> SetupReviewLayout {
        let compact = modal.width <= (COMPACT_WIDTH - WINDOW_MARGIN) * dpi;
        let footer_height = if compact {
            2. * BUTTON_HEIGHT + FOOTER_GAP
        } else {
            BUTTON_HEIGHT
        };
        let header = header_rect(modal, dpi);
        // Keep full-size controls until the window cannot hold the fixed bands and a body row.
        let unit = dpi
            .min(
                (modal.height - header.height)
                    / (30. + MIN_BODY_HEIGHT + 22. + footer_height + 13.),
            )
            .min(modal.width / 74.);
        let inset = (MODAL_HEADER_INSET * unit).min(modal.width / 2.);
        let inner = Rect::new(
            modal.x + inset,
            header.bottom(),
            (modal.width - 2. * inset).max(0.),
            modal.height - header.height,
        );
        let context = Rect::new(inner.x, inner.y, inner.width, 30. * unit);
        let footer = Rect::new(
            inner.x,
            inner.bottom() - (footer_height + 13.) * unit,
            inner.width,
            footer_height * unit,
        );
        let feedback = Rect::new(inner.x, footer.y - 22. * unit, inner.width, 22. * unit);
        let body = Rect::new(
            inner.x,
            context.bottom(),
            inner.width,
            (feedback.y - context.bottom()).max(0.),
        );
        let body_unit = unit.min(modal.width / 350.);
        let content_height = HEIGHT * unit;
        let content_end = if self.dependency_install().is_some() {
            0.825
        } else {
            0.752
        };
        let body_height = (content_end - BODY_START) * content_height;
        let max_scroll = (body_height - body.height).max(0.);
        let scroll = (self.body_scroll * unit).clamp(0., max_scroll);
        let scrollbar = (max_scroll > 0.)
            .then(|| vertical_scrollbar(body, unit, body_height, scroll / max_scroll));
        let body_content = Rect::new(
            body.x,
            body.y - BODY_START * content_height - scroll,
            (body.width - scrollbar.map_or(0., |_| SCROLLBAR_GUTTER * unit)).max(0.),
            content_height,
        );
        let mut layout = SetupReviewLayout {
            header,
            context,
            body,
            feedback,
            footer,
            compact,
            unit,
            body_unit,
            scrollbar,
            body_content,
            scroll,
            max_scroll,
            controls: Vec::new(),
        };
        let controls = self.ordered_controls();
        layout.controls = controls
            .into_iter()
            .filter(|control| control.in_body())
            .map(|control| {
                let (x, y, width, height) = match control {
                    Control::Command(index) => (0., 0.225 + index as f32 * 0.135, 0.719, 0.068),
                    Control::Launch(index) => (0.735, 0.225 + index as f32 * 0.135, 0.265, 0.068),
                    Control::Agent => (0.735, BODY_START, 0.265, 0.068),
                    Control::Tool => (0., 0.615, 0.38, 0.071),
                    Control::Install => (0.395, 0.615, 0.27, 0.071),
                    Control::Guide => (0.68, 0.615, 0.32, 0.071),
                    Control::Dependencies => (0., 0.747, 1., 0.068),
                    _ => unreachable!("footer controls have a separate layout"),
                };
                let slot = layout.body_region(x, y, width, height);
                let rect = match control {
                    Control::Command(_) | Control::Agent | Control::Tool => field_in(slot, unit),
                    _ => button_in(slot, unit),
                };
                (control, rect)
            })
            .chain(layout.footer_actions())
            .collect();
        layout
    }

    fn scroll_body_to(&mut self, layout: &SetupReviewLayout, offset: f32) -> bool {
        let offset = offset.clamp(0., layout.max_scroll);
        self.body_scroll = offset / layout.unit;
        offset != layout.scroll
    }

    pub fn scroll_body(&mut self, layout: &SetupReviewLayout, delta: f32) -> bool {
        self.scroll_body_to(layout, layout.scroll + delta)
    }

    pub fn scroll_body_to_fraction(&mut self, layout: &SetupReviewLayout, fraction: f32) -> bool {
        self.scroll_body_to(layout, fraction * layout.max_scroll)
    }

    pub fn reveal_control(&mut self, layout: &SetupReviewLayout, control: Control) -> bool {
        if !control.in_body() {
            return false;
        }
        let Some((_, rect)) = layout.controls.iter().find(|(c, _)| *c == control) else {
            return false;
        };
        let delta = if rect.y < layout.body.y {
            rect.y - layout.body.y
        } else if rect.bottom() > layout.body.bottom() {
            rect.bottom() - layout.body.bottom()
        } else {
            0.
        };
        self.scroll_body(layout, delta)
    }
}
