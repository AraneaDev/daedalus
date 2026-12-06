//! Pixel geometry shared by every layout: rectangles, control heights and the
//! helpers that place a control inside a slot. Depends on nothing else in the crate.

/// Axis-aligned rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    #[cfg(test)]
    pub fn area(&self) -> f32 {
        self.width.max(0.0) * self.height.max(0.0)
    }

    pub fn intersection(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let width = self.right().min(other.right()) - x;
        let height = self.bottom().min(other.bottom()) - y;
        (width > 0. && height > 0.).then(|| Self::new(x, y, width, height))
    }

    pub fn contains(&self, px: f32, py: f32) -> bool {
        self.width > 0.0
            && self.height > 0.0
            && px >= self.x
            && px < self.x + self.width
            && py >= self.y
            && py < self.y + self.height
    }
}

/// A sub-rectangle expressed as fractions of its parent's width and height.
pub fn relative_rect(parent: Rect, x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect::new(
        parent.x + parent.width * x,
        parent.y + parent.height * y,
        parent.width * width,
        parent.height * height,
    )
}

pub(crate) const MODAL_HEADER_HEIGHT: f32 = 38.;
pub(crate) const MODAL_HEADER_INSET: f32 = 13.;
pub(crate) const BUTTON_HEIGHT: f32 = 29.;
pub(crate) const FIELD_HEIGHT: f32 = 34.;

pub(crate) fn button_in(slot: Rect, scale: f32) -> Rect {
    control_in(slot, BUTTON_HEIGHT * scale)
}

pub(crate) fn modal_header_height(modal: Rect, logical_height: f32, scale: f32) -> f32 {
    // Reserve room for the body and footer in exceptionally short windows.
    (logical_height * scale).min(modal.height / 2.)
}

pub(crate) fn modal_header_content(header: Rect, scale: f32) -> Rect {
    let border = scale.round().max(1.).min(header.height);
    let inset = (MODAL_HEADER_INSET - 1.) * scale + border;
    let left = (header.x + inset).round();
    let right = (header.right() - inset).round();
    Rect::new(
        left,
        header.y + border,
        (right - left).max(0.),
        header.height - border,
    )
}

pub(crate) fn modal_header_action(header: Rect, scale: f32) -> Rect {
    let content = modal_header_content(header, scale);
    let size = (BUTTON_HEIGHT * scale)
        .min(content.height)
        .min(content.width);
    control_in(
        Rect::new(content.right() - size, content.y, size, content.height),
        size,
    )
}

pub(crate) fn field_in(slot: Rect, scale: f32) -> Rect {
    control_in(slot, FIELD_HEIGHT * scale)
}

fn control_in(slot: Rect, height: f32) -> Rect {
    let height = slot.height.min(height);
    Rect {
        y: slot.y + (slot.height - height) / 2.,
        height,
        ..slot
    }
}

pub(crate) const SCROLLBAR_GUTTER: f32 = 10.;

pub(crate) fn vertical_scrollbar(
    viewport: Rect,
    scale: f32,
    content_height: f32,
    fraction: f32,
) -> (Rect, Rect) {
    let track = Rect::new(
        viewport.right() - 5. * scale,
        viewport.y,
        3. * scale,
        viewport.height,
    );
    let height = (track.height * viewport.height / content_height)
        .clamp((18. * scale).min(track.height), track.height);
    let y = track.y + (track.height - height) * fraction;
    (track, Rect::new(track.x, y, track.width, height))
}
