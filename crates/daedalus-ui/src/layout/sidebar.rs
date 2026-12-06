use super::overlays::sanitize_scale;
use super::{BUTTON_HEIGHT, LayoutMetrics, Rect, button_in};

/// Geometry shared by sidebar painting, scrolling and hit testing.
pub struct SidebarList {
    pub visible: std::ops::Range<usize>,
    pub arrows: Option<(Rect, Rect)>,
}

impl SidebarList {
    pub fn new(sidebar: Rect, count: usize, first: usize, scale: f32) -> Self {
        let m = LayoutMetrics::for_scale(scale);
        let available = (sidebar.height
            - m.sidebar_header_height
            - m.sidebar_pad
            - m.sidebar_new_btn_height
            - m.sidebar_row_gap)
            .max(0.0);
        let mut capacity =
            (available / (m.sidebar_row_height + m.sidebar_row_gap)).floor() as usize;
        if capacity == 0 && available >= m.header_height {
            capacity = 1;
        }
        let capacity = capacity.min(count);
        let start = first.min(count.saturating_sub(capacity));
        let arrows = (capacity > 0 && count > capacity).then(|| {
            let width = (24. * m.scale_factor).min(sidebar.width * 0.25);
            let right = sidebar.right() - m.sidebar_pad;
            (
                button_in(
                    Rect::new(
                        right - 2. * width,
                        sidebar.y,
                        width,
                        m.sidebar_header_height,
                    ),
                    m.scale_factor,
                ),
                button_in(
                    Rect::new(right - width, sidebar.y, width, m.sidebar_header_height),
                    m.scale_factor,
                ),
            )
        });
        Self {
            visible: start..start + capacity,
            arrows,
        }
    }

    #[cfg(test)]
    pub fn reveal(&self, index: usize) -> usize {
        if index < self.visible.start {
            index
        } else if index >= self.visible.end {
            (index + 1).saturating_sub(self.visible.len())
        } else {
            self.visible.start
        }
    }
}

/// Computes the rectangle of workspace row `index` inside the sidebar.
#[cfg(test)]
pub fn sidebar_workspace_rect(sidebar: Rect, index: usize, scale_factor: f32) -> Rect {
    let m = LayoutMetrics::for_scale(scale_factor);
    let x = sidebar.x + m.sidebar_pad;
    let w = (sidebar.width - 2.0 * m.sidebar_pad).max(0.0);
    let y = sidebar.y
        + m.sidebar_header_height
        + (index as f32) * (m.sidebar_row_height + m.sidebar_row_gap);
    let footer_top =
        sidebar.bottom() - m.sidebar_pad - m.sidebar_new_btn_height - m.sidebar_row_gap;
    Rect::new(x, y, w, m.sidebar_row_height.min((footer_top - y).max(0.0)))
}

/// Keeps the failed-run action inside the card and clear of its close control.
pub fn sidebar_failed_run_rect(card: Rect, scale_factor: f32) -> Rect {
    let scale = sanitize_scale(scale_factor);
    let close = sidebar_workspace_close_rect(card, scale);
    let right = (close.x - 4. * scale).max(card.x);
    let left = (right - 60. * scale).max(card.x);
    Rect::new(left, close.y, right - left, close.height)
}

/// Computes the compact close button rectangle in the top-right corner of a sidebar workspace card.
pub fn sidebar_workspace_close_rect(card: Rect, scale_factor: f32) -> Rect {
    let scale = sanitize_scale(scale_factor);
    let width = (24. * scale).min(card.width.max(0.));
    let y = (card.y + 4. * scale).min(card.bottom());
    let height = (BUTTON_HEIGHT * scale).min((card.bottom() - y).max(0.));
    let x = (card.right() - width - 4. * scale).max(card.x);
    Rect::new(x, y, width, height)
}

fn sidebar_footer_buttons_y(sidebar: Rect, workspace_count: usize, m: &LayoutMetrics) -> f32 {
    let after_cards = sidebar.y
        + m.sidebar_header_height
        + (workspace_count as f32) * (m.sidebar_row_height + m.sidebar_row_gap);
    after_cards
        .min(sidebar.bottom() - m.sidebar_pad - m.sidebar_new_btn_height)
        .max(sidebar.y + m.sidebar_header_height.min(sidebar.height))
}

fn sidebar_creation_rects(sidebar: Rect, count: usize, scale: f32) -> [Rect; 2] {
    let m = LayoutMetrics::for_scale(scale);
    let s = m.scale_factor;
    let inset = (8. * s).min(sidebar.width * 0.05);
    let gap = (6. * s).min(sidebar.width * 0.05);
    let width = ((sidebar.width - 2. * inset - gap) / 2.).clamp(0., 98. * s);
    let y = sidebar_footer_buttons_y(sidebar, count, &m);
    let height = m.sidebar_new_btn_height.min((sidebar.bottom() - y).max(0.));
    let x = sidebar.x + inset;
    [
        Rect::new(x, y, width, height),
        Rect::new(x + width + gap, y, width, height),
    ]
}

/// Computes the rectangle of the workspace creation action inside the sidebar.
pub fn sidebar_new_workspace_rect(sidebar: Rect, count: usize, scale: f32) -> Rect {
    sidebar_creation_rects(sidebar, count, scale)[0]
}

/// Computes the rectangle of the worktree creation action next to Workspace.
pub fn sidebar_new_worktree_rect(sidebar: Rect, count: usize, scale: f32) -> Rect {
    sidebar_creation_rects(sidebar, count, scale)[1]
}

/// Settings occupies the end of the workspace heading, before any paging arrows.
pub fn settings_button(header: Rect, arrows: Option<(Rect, Rect)>, scale: f32) -> Rect {
    let right = arrows.map_or(header.right(), |(up, _)| up.x);
    let width = (64. * scale).min((right - header.x) * 0.48);
    button_in(
        Rect::new(right - width, header.y, width, header.height),
        scale,
    )
}
