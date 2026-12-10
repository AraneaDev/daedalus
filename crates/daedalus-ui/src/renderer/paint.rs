use daedalus_proto::StatusLevel;

use super::badges::external_status_color;
use super::quads::QuadInstance;
use crate::layout::{Rect, WorkspaceLayout};
use crate::state::{AppState, ConnectionState};
use crate::theme::{Rgba, Theme};

pub(super) fn push_rect_border(
    quads: &mut Vec<QuadInstance>,
    rect: Rect,
    thickness: f32,
    color: Rgba,
) {
    if rect.width <= 0.0 || rect.height <= 0.0 || thickness <= 0.0 {
        return;
    }
    let t = thickness.min(rect.width * 0.5).min(rect.height * 0.5);
    // Top
    quads.push(QuadInstance::from_xywh(
        rect.x, rect.y, rect.width, t, color,
    ));
    // Bottom
    quads.push(QuadInstance::from_xywh(
        rect.x,
        rect.bottom() - t,
        rect.width,
        t,
        color,
    ));
    // Left
    quads.push(QuadInstance::from_xywh(
        rect.x,
        rect.y + t,
        t,
        (rect.height - 2.0 * t).max(0.0),
        color,
    ));
    // Right
    quads.push(QuadInstance::from_xywh(
        rect.right() - t,
        rect.y + t,
        t,
        (rect.height - 2.0 * t).max(0.0),
        color,
    ));
}

/// Keep colored label ink on an opaque surface; reserve tint for the outline.
pub(super) fn push_chrome_badge(
    quads: &mut Vec<QuadInstance>,
    rect: Rect,
    theme: &Theme,
    border_w: f32,
    accent: Rgba,
) {
    push_control(
        quads,
        rect,
        theme.bg_pane,
        accent,
        border_w,
        rect.height * 0.5,
    );
}

pub(super) fn selection_background(theme: &Theme) -> Rgba {
    if *theme == Theme::dark() {
        Rgba::from_rgb_u8(0x16, 0x2b, 0x23)
    } else if *theme == Theme::from_preset(crate::theme::ThemeName::DaedalusLight) {
        Rgba::from_rgb_u8(0xe5, 0xf3, 0xeb)
    } else {
        theme.border_focused.with_alpha(0.03)
    }
}

pub(super) fn push_control(
    quads: &mut Vec<QuadInstance>,
    rect: Rect,
    fill: Rgba,
    edge: Rgba,
    stroke: f32,
    radius: f32,
) {
    quads.push(QuadInstance::new(rect, fill).rounded(radius, 0.0, 0.04));
    quads.push(QuadInstance::new(rect, edge).rounded(radius, stroke, 0.0));
}

pub(super) const BOARD_ACTION_ICON_SIZE: f32 = 14.;
pub(super) const BOARD_ACTION_ICON_GAP: f32 = 7.;

pub(super) struct ApprovalStyle {
    pub(super) rect: Rect,
    pub(super) focused: bool,
    pub(super) hovered: bool,
}

pub(super) fn approval_style(
    item: &crate::agent_board::Item,
    state: &AppState,
    scale: f32,
) -> Option<ApprovalStyle> {
    use crate::agent_board::Appearance;
    use unicode_width::UnicodeWidthStr;

    if item.appearance != Appearance::Approval {
        return None;
    }
    let action = item.action.as_ref()?;
    // Keep the label and focus underline compact inside the full input target.
    let hit = item.rect;
    let icon_span = BOARD_ACTION_ICON_SIZE + BOARD_ACTION_ICON_GAP;
    let width = hit
        .width
        .min((item.label.width() as f32 * 8. + 20. + icon_span) * scale);
    let height = hit.height.min(23. * scale);
    Some(ApprovalStyle {
        rect: Rect::new(hit.x, hit.y + (hit.height - height) / 2., width, height),
        focused: state.agent_board.focused.as_ref() == Some(action),
        hovered: state.agent_board.hovered_action.as_ref() == Some(action),
    })
}

pub(super) fn push_focus_underline(
    quads: &mut Vec<QuadInstance>,
    rect: Rect,
    scale: f32,
    color: Rgba,
) {
    let inset = (8. * scale).min(rect.width * 0.25);
    let thickness = scale.max(1.).min(rect.height);
    quads.push(QuadInstance::from_xywh(
        rect.x + inset,
        rect.bottom() - thickness,
        rect.width - 2. * inset,
        thickness,
        color,
    ));
}

pub(super) fn paint_scrollbar(
    quads: &mut Vec<QuadInstance>,
    track: Rect,
    thumb: Rect,
    theme: &Theme,
    scale: f32,
) {
    quads.push(QuadInstance::new(
        track,
        theme.border_unfocused.with_alpha(0.35),
    ));
    quads.push(QuadInstance::new(thumb, theme.text_muted).rounded(2. * scale, 0., 0.));
}

pub(super) fn chrome_tooltip(
    state: &AppState,
    layout: &WorkspaceLayout,
    scale: f32,
) -> Option<(&'static str, Rect)> {
    if state.has_input_overlay() {
        return None;
    }
    use crate::agent_board::Action as BoardAction;
    let refresh = [
        (
            BoardAction::CheckBoard,
            daedalus_proto::board_copy::REFRESH_BOARD,
            false,
        ),
        (
            BoardAction::Request(daedalus_proto::agent_bus::Request::List),
            daedalus_proto::board_copy::REFRESH_BOARD,
            true,
        ),
        (
            BoardAction::RefreshActivity,
            crate::agent_board::ACTIVITY_REFRESH_LABEL,
            true,
        ),
    ]
    .into_iter()
    .find(|(action, _, _)| {
        state.agent_board.hovered_action.as_ref() == Some(action)
            || state.agent_board.focused.as_ref() == Some(action)
    });
    let (label, button, header, inline) = if let Some(tool) = state.hover.terminal_tool {
        let (_, button) = layout
            .terminal_tools
            .iter()
            .find(|(visible, _)| *visible == tool)?;
        (
            tool.label(),
            *button,
            layout.pane(state.focused_role)?.header,
            false,
        )
    } else if state.hover.sidebar_sharing {
        let (_, button) = layout.sidebar_sharing?;
        let sidebar = layout.sidebar?;
        (
            "Sharing",
            button,
            Rect::new(sidebar.x, button.y, sidebar.width, button.height),
            false,
        )
    } else if let Some((action, label, inline)) = refresh {
        let board = layout.agent_board.as_ref()?;
        let button = board
            .items
            .iter()
            .find(|item| item.action.as_ref() == Some(&action) && item.refresh_icon_only(scale))?
            .visible_rect();
        (
            label,
            button,
            Rect::new(board.bounds.x, button.y, board.bounds.width, button.height),
            inline,
        )
    } else {
        let control = state.hover.workspace_control?;
        let header = layout.workspace_header?;
        let toolbar = layout.workspace_toolbar(scale)?;
        if control.is_view_tab() && toolbar.tabs_labeled {
            return None;
        }
        (control.label(state), toolbar.rect(control), header, false)
    };
    let preferred_width = (label.len() as f32 * 7. + 20.) * scale;
    let width = preferred_width.min(header.width);
    let height = if width < preferred_width { 44. } else { 25. } * scale;
    let after_button = button.right() + 4. * scale;
    if inline && after_button + width <= header.right() {
        return Some((
            label,
            Rect::new(
                after_button,
                button.y + (button.height - height) / 2.,
                width,
                height,
            ),
        ));
    }
    let left = (button.x + (button.width - width) / 2.).clamp(header.x, header.right() - width);
    Some((
        label,
        Rect::new(left, header.bottom() + 2. * scale, width, height),
    ))
}

pub(super) fn banner_appearance(state: &AppState, theme: &Theme) -> (Rgba, Option<(String, Rgba)>) {
    if !state.workspace_banner_allowed() {
        return (theme.bg_header, None);
    }
    let message = if state.connection != ConnectionState::Connected {
        if let Some((msg, true, _)) = &state.toast.current {
            Some((msg.clone(), theme.status_err))
        } else {
            let label = if state.connection == ConnectionState::Connecting {
                "Connecting to daedalusd…"
            } else {
                "Reconnecting to daedalusd…"
            };
            Some((label.to_owned(), theme.status_busy))
        }
    } else if let Some((message, error, _)) = &state.toast.current {
        Some((
            message.clone(),
            if let Some(level) = state.toast.widget_level {
                match level {
                    StatusLevel::Info => theme.text_muted,
                    _ => external_status_color(level, theme),
                }
            } else if *error {
                theme.status_err
            } else {
                theme.status_ok
            },
        ))
    } else if !state.has_input_overlay() && state.widget_action_in_view() {
        Some((
            crate::state::WIDGET_ACTION_PROGRESS.into(),
            theme.text_muted,
        ))
    } else {
        None
    };
    (theme.bg_header, message)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_cell_run_quad(
    quads: &mut Vec<QuadInstance>,
    viewport: Rect,
    row_y: f32,
    start_col: usize,
    end_col_excl: usize,
    cell_w: f32,
    cell_h: f32,
    color: Rgba,
) {
    if end_col_excl <= start_col {
        return;
    }
    let x = viewport.x + (start_col as f32) * cell_w;
    let w = (((end_col_excl - start_col) as f32) * cell_w).min((viewport.right() - x).max(0.0));
    if w > 0.0 {
        quads.push(QuadInstance::from_xywh(x, row_y, w, cell_h, color));
    }
}

/// The colour a tone draws in.
pub(super) fn tone_color(theme: &Theme, tone: daedalus_proto::board_copy::Tone) -> Rgba {
    use daedalus_proto::board_copy::Tone;
    match tone {
        Tone::Working => theme.status_ok,
        Tone::Waiting => theme.status_busy,
        Tone::Bad => theme.status_err,
        Tone::Muted => theme.text_muted,
        Tone::Accent => theme.border_focused,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_banner_distinguishes_startup_from_a_lost_session() {
        let theme = Theme::dark();
        let mut state = AppState::new();
        assert_eq!(
            banner_appearance(&state, &theme).1.unwrap().0,
            "Connecting to daedalusd…"
        );
        state.connection = ConnectionState::Connected;
        assert!(banner_appearance(&state, &theme).1.is_none());
        state.persistence_health =
            Some(daedalus_proto::PersistenceHealth::TemporarySnapshotRejected);
        assert!(banner_appearance(&state, &theme).1.is_none());
        state.show_toast("Workspace opened", false);
        let message = banner_appearance(&state, &theme).1.unwrap().0;
        assert_eq!(message, "Workspace opened");
        state.toast.current = None;
        state.connection = ConnectionState::Reconnecting;
        assert_eq!(
            banner_appearance(&state, &theme).1.unwrap().0,
            "Reconnecting to daedalusd…"
        );
    }
}
