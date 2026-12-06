use crate::geometry::BUTTON_HEIGHT;

pub const SIDEBAR_LOGICAL_WIDTH: f32 = 240.0;
pub const HEADER_LOGICAL_HEIGHT: f32 = BUTTON_HEIGHT + 2.0;
pub const BANNER_LOGICAL_HEIGHT: f32 = 24.0;
pub const VIEWPORT_LOGICAL_PAD: f32 = 6.0;
pub const SIDEBAR_HEADER_LOGICAL_HEIGHT: f32 = 32.0;
pub const SIDEBAR_ROW_LOGICAL_HEIGHT: f32 = 64.0;
pub const SIDEBAR_ROW_LOGICAL_GAP: f32 = 4.0;
pub const SIDEBAR_PAD_LOGICAL: f32 = 6.0;
pub const SIDEBAR_NEW_BTN_LOGICAL_HEIGHT: f32 = BUTTON_HEIGHT;

/// Physical-pixel layout metrics derived from a window's HiDPI `scale_factor`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutMetrics {
    pub scale_factor: f32,
    pub sidebar_width: f32,
    pub header_height: f32,
    pub banner_height: f32,
    pub viewport_pad: f32,
    pub sidebar_header_height: f32,
    pub sidebar_row_height: f32,
    pub sidebar_row_gap: f32,
    pub sidebar_pad: f32,
    pub sidebar_new_btn_height: f32,
}

impl LayoutMetrics {
    pub fn for_scale(scale_factor: f32) -> Self {
        let s = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            1.0
        };
        Self {
            scale_factor: s,
            sidebar_width: SIDEBAR_LOGICAL_WIDTH * s,
            header_height: HEADER_LOGICAL_HEIGHT * s,
            banner_height: BANNER_LOGICAL_HEIGHT * s,
            viewport_pad: VIEWPORT_LOGICAL_PAD * s,
            sidebar_header_height: SIDEBAR_HEADER_LOGICAL_HEIGHT * s,
            sidebar_row_height: SIDEBAR_ROW_LOGICAL_HEIGHT * s,
            sidebar_row_gap: SIDEBAR_ROW_LOGICAL_GAP * s,
            sidebar_pad: SIDEBAR_PAD_LOGICAL * s,
            sidebar_new_btn_height: SIDEBAR_NEW_BTN_LOGICAL_HEIGHT * s,
        }
    }
}
