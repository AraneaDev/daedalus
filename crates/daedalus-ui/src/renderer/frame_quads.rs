use super::footer_widget::FooterWidget;
use super::inline_image::{Frame, Images};
use super::{
    banner_appearance, overlay_quads::collect_overlay_quads, paint_scrollbar, pane,
    push_chrome_badge, push_control, push_focus_underline, quads::QuadInstance, sidebar,
    sidebar::SidebarCards,
};
use crate::layout::overlays::sanitize_scale;
use crate::layout::{Rect, WorkspaceLayout};
use crate::state::AppState;
use crate::theme::{Rgba, Theme};

/// Pure Pass 1 quad collector (headless-testable without a GPU).
///
/// Returns `(quads, base_quad_count)` where `0..base_quad_count` are rendered beneath base text
/// and `base_quad_count..quads.len()` are modal overlay quads rendered above base text.
pub fn collect_quads(
    state: &AppState,
    layout: &WorkspaceLayout,
    theme: &Theme,
    screen_w: f32,
    screen_h: f32,
    scale_factor: f32,
    cell_size: (f32, f32),
) -> (Vec<QuadInstance>, u32) {
    let scale = sanitize_scale(scale_factor);
    let cards = layout.sidebar.map(|sidebar| {
        SidebarCards::new(
            state,
            sidebar,
            scale,
            theme,
            layout.sidebar_content.as_ref(),
        )
    });
    let frame = collect_prepared_quads(
        state,
        layout,
        theme,
        (screen_w, screen_h),
        scale,
        Frame {
            cell: cell_size,
            images: &mut Images::default(),
            now: std::time::Instant::now(),
        },
        cards.as_ref(),
    );
    (frame.quads, frame.base_quad_count)
}

pub(super) struct PreparedQuads {
    pub quads: Vec<QuadInstance>,
    pub base_quad_count: u32,
    pub clips: Vec<(std::ops::Range<u32>, Rect)>,
}

pub(super) fn collect_prepared_quads(
    state: &AppState,
    layout: &WorkspaceLayout,
    theme: &Theme,
    (screen_w, screen_h): (f32, f32),
    s: f32,
    mut frame: Frame<'_>,
    cards: Option<&SidebarCards>,
) -> PreparedQuads {
    let border_w = s.round().max(1.0);
    let mut quads = Vec::with_capacity(256);

    let mut clips = Vec::new();
    if let Some(clip) = layout.sidebar.zip(cards).and_then(|(sidebar, cards)| {
        let rows = collect_sidebar_quads(&mut quads, state, sidebar, theme, s, border_w, cards);
        let viewport = cards.list.viewport;
        let partial = cards
            .list
            .rects
            .first()
            .is_some_and(|rect| rect.y < viewport.y)
            || cards
                .list
                .rects
                .last()
                .is_some_and(|rect| rect.bottom() > viewport.bottom());
        (!rows.is_empty() && partial).then_some((rows, viewport))
    }) {
        clips.push(clip);
    }

    if let Some(toggle) = layout.sidebar_toggle {
        quads.push(QuadInstance::new(toggle, theme.bg_sidebar));
        if layout.sidebar.is_some() {
            quads.push(QuadInstance::from_xywh(
                toggle.x,
                toggle.bottom() - border_w,
                toggle.width,
                border_w,
                theme.border_unfocused,
            ));
        }
        let settings = layout.workspace_toolbar(s).is_none().then(|| {
            crate::layout::settings_button(toggle, cards.and_then(|cards| cards.list.arrows), s)
        });
        let primary = layout.run_tests_button.or(layout.launch_button);
        for button in [
            layout.layout_button,
            layout.run_tests_button,
            layout.launch_button,
            settings,
        ]
        .into_iter()
        .flatten()
        .filter(|button| layout.launch_button != Some(*button))
        {
            let surface = Rect::new(
                button.x + 1. * s,
                button.y + 4. * s,
                (button.width - 2. * s).max(0.),
                (button.height - 8. * s).max(0.),
            );
            let accented = primary == Some(button);
            let (fill, stroke) = if accented {
                (
                    theme.border_focused.with_alpha(0.07),
                    theme.border_focused.with_alpha(0.25),
                )
            } else {
                (theme.bg_header, theme.border_unfocused.with_alpha(0.65))
            };
            push_control(&mut quads, surface, fill, stroke, border_w, 6. * s);
        }
    }

    if let Some(bar) = layout.cargo_bar.or(layout.widget_bar) {
        quads.push(QuadInstance::new(bar, theme.bg_sidebar));
        quads.push(QuadInstance::from_xywh(
            bar.x,
            bar.y,
            bar.width,
            border_w,
            theme.border_unfocused,
        ));
        for (_, button) in layout.cargo_buttons(s) {
            quads.push(QuadInstance::new(button, theme.bg_sidebar).rounded(5. * s, 0., 0.));
        }
        for &(index, button) in &layout.widget_buttons {
            if let Some(widget) = FooterWidget::get(state, index) {
                widget.paint(&mut quads, button, layout.widget_row(index), theme, s);
            } else {
                quads.push(QuadInstance::new(button, theme.bg_sidebar).rounded(5. * s, 0., 0.));
            }
        }
    }
    if let Some((_, rect)) = state.output_focus_target(layout) {
        push_focus_underline(&mut quads, rect, s, theme.text_muted);
    }

    frame.images.begin();
    paint_panes(&mut quads, state, layout, theme, s, border_w, &mut frame);
    paint_workspace_header(&mut quads, state, layout, theme, s, border_w);
    paint_board(&mut quads, &mut clips, state, layout, theme, s, border_w);

    if let Some(notice) = layout.persistence_notice {
        quads.push(QuadInstance::new(notice, theme.bg_header));
        quads.push(QuadInstance::from_xywh(
            notice.x,
            notice.y,
            (2. * s).min(notice.width),
            notice.height,
            theme.status_busy,
        ));
        quads.push(QuadInstance::from_xywh(
            notice.x,
            notice.bottom() - border_w,
            notice.width,
            border_w,
            theme.border_unfocused,
        ));
    }

    let base_quad_count = quads.len() as u32;

    // Foreground placements cover terminal glyphs but stay below modal controls.
    frame.images.finish(&mut quads);
    paint_top_overlays(
        &mut quads,
        state,
        layout,
        theme,
        (screen_w, screen_h),
        s,
        border_w,
    );
    PreparedQuads {
        quads,
        base_quad_count,
        clips,
    }
}

fn paint_panes(
    quads: &mut Vec<QuadInstance>,
    state: &AppState,
    layout: &WorkspaceLayout,
    theme: &Theme,
    s: f32,
    border_w: f32,
    frame: &mut Frame<'_>,
) {
    // 3. Semantic panes (background, header, pills, merged cell bgs, selection, decorations, cursor, border).
    for pane_rect in &layout.panes {
        pane::collect_pane_quads(quads, pane_rect, state, theme, s, border_w, frame);
    }

    if state.active_workspace_id.is_some()
        && let Some(pane) = layout.pane(state.focused_role)
        && (state.zoomed() || pane.has_split_tabs)
    {
        let selected = if state.image_preview_selected() {
            layout.preview_tab.map(|tab| tab.rect)
        } else if layout.named_tabs.is_empty() {
            crate::layout::session_tabs(pane, s)
                .into_iter()
                .find_map(|(role, rect)| (role == state.focused_role).then_some(rect))
        } else {
            state.focused_pane_id().and_then(|id| {
                layout
                    .named_tabs
                    .iter()
                    .find(|tab| tab.kind.session() == Some(id))
                    .and_then(|tab| layout.visible_terminal_tab(tab))
            })
        };
        if let Some(tab) = selected {
            let surface = Rect::new(
                tab.x + s,
                tab.y + 2.0 * s,
                (tab.width - 2.0 * s).max(0.0),
                (tab.height - 4.0 * s).max(0.0),
            );
            let mut fill = theme.bg_header.to_array();
            for (background, text) in fill[..3].iter_mut().zip(theme.text_primary.to_array()) {
                *background += (text - *background) * 0.08;
            }
            quads.push(QuadInstance::new(surface, Rgba(fill)).rounded(5.0 * s, 0.0, 0.0));
            quads.push(
                QuadInstance::from_xywh(
                    surface.x + 3.0 * s,
                    tab.bottom() - 2.0 * s,
                    (surface.width - 6.0 * s).max(0.0),
                    2.0 * s,
                    theme.border_focused,
                )
                .rounded(s, 0.0, 0.0),
            );
        }
    }

    if let Some(scroll) = layout.terminal_tab_scroll {
        let (track, thumb) = scroll.scrollbar;
        paint_scrollbar(quads, track, thumb, theme, s);
    }

    if state.active_workspace_id.is_some() {
        for handle in layout.dividers(s) {
            let grip = handle.grip(s);
            let focused = state.focused_divider() == Some(handle.divider);
            if focused {
                quads.push(QuadInstance::new(
                    handle.bounds,
                    theme.text_muted.with_alpha(0.16),
                ));
            }
            let color = if focused {
                theme.text_primary
            } else {
                theme.text_muted
            };
            quads.push(QuadInstance::new(grip, color).rounded(s, 0., 0.));
        }
    }

    for (_, rect) in &layout.insight_rows {
        let body = Rect::new(
            rect.x + 2. * s,
            rect.y + 2. * s,
            (rect.width - 4. * s).max(0.),
            (rect.height - 4. * s).max(0.),
        );
        quads.push(QuadInstance::new(body, theme.bg_sidebar).rounded(5. * s, 0., 0.));
    }
}

fn paint_workspace_header(
    quads: &mut Vec<QuadInstance>,
    state: &AppState,
    layout: &WorkspaceLayout,
    theme: &Theme,
    s: f32,
    border_w: f32,
) {
    for tab in &layout.task_tabs {
        quads.push(QuadInstance::new(
            tab.rect,
            if tab.selected {
                theme.border_focused.with_alpha(0.13)
            } else {
                theme.bg_header
            },
        ));
        if tab.selected {
            push_focus_underline(quads, tab.rect, s, theme.border_focused);
        }
    }
    if let Some(header) = layout.workspace_header {
        quads.push(QuadInstance::new(header, theme.bg_header));
        quads.push(QuadInstance::from_xywh(
            header.x,
            header.bottom() - border_w,
            header.width,
            border_w,
            theme.border_unfocused,
        ));
        if let Some(toolbar) = layout.workspace_toolbar(s) {
            for (control, rect) in toolbar.controls {
                if control.is_selected_view(layout.agent_board.is_some()) {
                    push_control(
                        quads,
                        rect,
                        theme.border_focused.with_alpha(0.10),
                        theme.border_focused.with_alpha(0.30),
                        border_w,
                        5. * s,
                    );
                    push_focus_underline(quads, rect, s, theme.border_focused);
                } else if state.hover.workspace_control == Some(control) {
                    quads.push(
                        QuadInstance::new(rect, theme.border_focused.with_alpha(0.055)).rounded(
                            5. * s,
                            0.,
                            0.,
                        ),
                    );
                }
            }
            let theme_button = toolbar.rect(crate::layout::WorkspaceControl::Theme);
            quads.push(QuadInstance::from_xywh(
                theme_button.x - 4. * s,
                theme_button.y + 5. * s,
                border_w,
                (theme_button.height - 10. * s).max(0.),
                theme.border_unfocused,
            ));
        }
    }
}

fn paint_board(
    quads: &mut Vec<QuadInstance>,
    clips: &mut Vec<(std::ops::Range<u32>, Rect)>,
    state: &AppState,
    layout: &WorkspaceLayout,
    theme: &Theme,
    s: f32,
    border_w: f32,
) {
    if let Some(board) = &layout.agent_board {
        quads.push(QuadInstance::new(board.bounds, theme.bg_pane));
        quads.push(QuadInstance::from_xywh(
            board.bounds.x,
            board.bounds.y,
            border_w,
            board.bounds.height,
            theme.border_unfocused,
        ));
        // The side regions sit on the sidebar surface, a little wider than their rows.
        let regions = &board.regions;
        let pad = 8. * s;
        if board.team_scroll.is_some() || board.conversation_scroll.is_some() {
            for (region, scroll) in [
                (Some(regions.team), board.team_scroll.as_ref()),
                (regions.conversation, board.conversation_scroll.as_ref()),
            ] {
                if let (Some(rect), Some(_)) = (region, scroll) {
                    quads.push(QuadInstance::from_xywh(
                        rect.x - pad,
                        rect.y - pad,
                        rect.width + 2. * pad,
                        rect.height + 2. * pad,
                        theme.bg_sidebar,
                    ));
                }
            }
        }
        if let Some(drawer) = regions.drawer {
            quads.push(QuadInstance::from_xywh(
                drawer.x - pad,
                drawer.y - pad,
                drawer.width + 2. * pad,
                drawer.height + 2. * pad,
                theme.bg_sidebar,
            ));
            quads.push(QuadInstance::from_xywh(
                drawer.x - pad,
                drawer.y - pad,
                border_w,
                drawer.height + 2. * pad,
                theme.border_unfocused,
            ));
        }
        if let Some(footer) = board.editor_footer {
            quads.push(QuadInstance::new(footer, theme.bg_sidebar));
            quads.push(QuadInstance::from_xywh(
                footer.x,
                footer.y,
                footer.width,
                border_w.min(footer.height),
                theme.border_unfocused,
            ));
        }
        for batch in board.items.chunk_by(|a, b| a.clip == b.clip) {
            let start = quads.len() as u32;
            for item in batch {
                paint_board_item(quads, item, state, theme, s, border_w);
            }
            if let Some(clip) = batch[0].clip
                && (quads.len() as u32) > start
            {
                clips.push((start..quads.len() as u32, clip));
            }
        }
        for (track, thumb) in board
            .scrolls()
            .into_iter()
            .filter_map(|(_, scroll)| scroll.and_then(|scroll| scroll.scrollbar))
        {
            paint_scrollbar(quads, track, thumb, theme, s);
        }
    }
}

fn paint_board_item(
    quads: &mut Vec<QuadInstance>,
    item: &crate::agent_board::Item,
    state: &AppState,
    theme: &Theme,
    s: f32,
    border_w: f32,
) {
    use crate::agent_board::Appearance;
    // The client mark is a small rounded square in the client's colour.
    if let Appearance::ClientMark(letter) = item.appearance {
        let colour = match letter {
            'C' => Rgba::from_rgb_u8(0xd9, 0x77, 0x57),
            'X' => Rgba::from_rgb_u8(0x9a, 0xa4, 0xff),
            'A' => Rgba::from_rgb_u8(0x4f, 0xa3, 0xf7),
            _ => theme.text_muted,
        };
        quads.push(QuadInstance::new(item.rect, colour).rounded(4. * s, 0.0, 0.0));
        return;
    }
    if matches!(item.appearance, Appearance::StatePill(_) | Appearance::Pill) {
        let colour = match item.appearance {
            Appearance::StatePill(tone) => super::tone_color(theme, tone),
            _ => theme.text_muted,
        };
        push_control(
            quads,
            item.rect,
            colour.with_alpha(0.12),
            colour.with_alpha(0.45),
            border_w,
            item.rect.height / 2.,
        );
        return;
    }

    // A result card: the plain card surface, edged on the left in its outcome's tone.
    if let Appearance::ResultCard { tone } = item.appearance {
        push_control(
            quads,
            item.rect,
            theme.bg_header,
            theme.border_unfocused,
            border_w,
            6. * s,
        );
        quads.push(QuadInstance::from_xywh(
            item.rect.x,
            item.rect.y + 6. * s,
            (3. * s).min(item.rect.width),
            (item.rect.height - 12. * s).max(0.),
            super::tone_color(theme, tone),
        ));
        return;
    }

    if let Appearance::BoardFeedback { failed } = item.appearance {
        quads.push(QuadInstance::new(item.rect, theme.bg_header));
        quads.push(QuadInstance::from_xywh(
            item.rect.x,
            item.rect.y,
            (2. * s).min(item.rect.width),
            item.rect.height,
            if failed {
                theme.status_err
            } else {
                theme.border_focused
            },
        ));
        return;
    }
    let focused =
        item.action.is_some() && state.agent_board.focused.as_ref() == item.action.as_ref();
    if let Appearance::Checkbox { checked } = item.appearance {
        if focused {
            push_board_focus_ring(quads, item.rect, theme, s);
        }
        push_control(
            quads,
            item.checkbox_bounds(s),
            if checked {
                theme.border_focused.with_alpha(0.16)
            } else {
                theme.bg_header
            },
            if checked {
                theme.border_focused
            } else {
                theme.text_muted
            },
            border_w,
            3. * s,
        );
        return;
    }
    let (fill, stroke) = match item.appearance {
        Appearance::Card => (theme.bg_sidebar, theme.border_unfocused),
        Appearance::AttentionSurface => (theme.bg_header, theme.border_unfocused),
        Appearance::AgentCard { selected } => (
            if selected {
                theme.border_focused.with_alpha(0.08)
            } else {
                theme.bg_header
            },
            if selected {
                theme.border_focused.with_alpha(0.8)
            } else {
                theme.border_unfocused
            },
        ),
        Appearance::Task { selected } => (
            if selected {
                theme.border_focused.with_alpha(0.12)
            } else {
                theme.bg_header
            },
            theme.border_unfocused,
        ),
        Appearance::Primary => (
            theme.border_focused.with_alpha(0.10),
            theme.border_focused.with_alpha(0.45),
        ),
        // A chosen tab or option keeps the plain surface and marks the choice with its
        // outline and text, so it does not read as an action to press.
        Appearance::Selected => (theme.bg_header, theme.border_focused.with_alpha(0.8)),
        Appearance::PendingChoice => (
            theme.bg_header,
            theme.branch_accent.unwrap_or(theme.text_muted),
        ),
        Appearance::Danger => (theme.bg_header, theme.status_err.with_alpha(0.55)),
        Appearance::DisabledRemove(_)
        | Appearance::DisabledAttention
        | Appearance::DisabledPicker => (
            theme.bg_header.with_alpha(0.64),
            theme.border_unfocused.with_alpha(0.64),
        ),
        Appearance::Button | Appearance::Input | Appearance::Menu => {
            (theme.bg_header, theme.border_unfocused)
        }
        // A header popover floats over the board on the picker surface.
        Appearance::Popover => (theme.picker_bg.with_alpha(1.0), theme.border_unfocused),
        // A plan table cell that opens its task only shows the focus ring.
        Appearance::TableCell if focused => {
            push_board_focus_ring(quads, item.rect, theme, s);
            return;
        }
        _ => return,
    };
    push_control(quads, item.rect, fill, stroke, border_w, 6. * s);
    if item.appearance == Appearance::AttentionSurface {
        quads.push(QuadInstance::from_xywh(
            item.rect.x,
            item.rect.y + 6. * s,
            (3. * s).min(item.rect.width),
            (item.rect.height - 12. * s).max(0.),
            theme.status_busy,
        ));
    }
    if focused {
        push_board_focus_ring(quads, item.rect, theme, s);
    }
}

/// Keyboard focus on an Agent Board control: a 2 px ring in the primary text colour, which
/// stands out from every control fill and border in all themes.
fn push_board_focus_ring(quads: &mut Vec<QuadInstance>, rect: Rect, theme: &Theme, s: f32) {
    quads.push(QuadInstance::new(rect, theme.text_primary).rounded(6. * s, 2. * s, 0.0));
}

fn paint_top_overlays(
    quads: &mut Vec<QuadInstance>,
    state: &AppState,
    layout: &WorkspaceLayout,
    theme: &Theme,
    screen: (f32, f32),
    s: f32,
    border_w: f32,
) {
    if let Some(banner) = layout.banner
        && let (fill, Some((text, color))) = banner_appearance(state, theme)
    {
        let border =
            if text != crate::state::WIDGET_ACTION_PROGRESS && state.toast.widget_level.is_none() {
                color
            } else {
                theme.border_unfocused
            };
        push_control(quads, banner, fill, border, border_w, 5. * s);
    }

    collect_overlay_quads(quads, state, layout, theme, screen, s, border_w);
    if let Some((_, tooltip)) = super::chrome_tooltip(state, layout, s) {
        push_control(
            quads,
            tooltip,
            theme.picker_bg.with_alpha(1.0),
            theme.border_unfocused,
            border_w,
            5. * s,
        );
    }
}

fn paint_selected_row(quads: &mut Vec<QuadInstance>, rect: Rect, theme: &Theme, s: f32) {
    quads.push(QuadInstance::new(rect, super::selection_background(theme)).rounded(4. * s, 0., 0.));
    quads.push(
        QuadInstance::from_xywh(
            rect.x,
            rect.y + s,
            2. * s,
            (rect.height - 2. * s).max(0.),
            theme.border_focused,
        )
        .rounded(s, 0., 0.),
    );
}

pub(super) fn collect_sidebar_quads(
    quads: &mut Vec<QuadInstance>,
    state: &AppState,
    sidebar: Rect,
    theme: &Theme,
    s: f32,
    border_w: f32,
    cards: &SidebarCards,
) -> std::ops::Range<u32> {
    quads.push(QuadInstance::new(sidebar, theme.bg_sidebar));
    // Right divider border
    quads.push(QuadInstance::from_xywh(
        sidebar.right() - border_w,
        sidebar.y,
        border_w,
        sidebar.height,
        theme.border_unfocused,
    ));

    let first_card_quad = quads.len() as u32;
    for (idx, card) in cards.indices.iter().copied().zip(&cards.cards) {
        let ws = &state.workspaces[idx];
        let row_rect = card.rect;
        let is_active = state.active_workspace_id == Some(ws.id);
        if is_active {
            paint_selected_row(quads, row_rect, theme, s);
        } else if card.needs_reply {
            quads.push(
                QuadInstance::new(row_rect, theme.status_busy.with_alpha(0.05)).rounded(
                    4.0 * s,
                    0.0,
                    0.,
                ),
            );
        }

        if card.full {
            let size = 6. * s;
            quads.push(
                QuadInstance::from_xywh(
                    row_rect.x + 29. * s,
                    row_rect.y + 48. * s,
                    size,
                    size,
                    card.dot,
                )
                .rounded(size * 0.5, 0., 0.),
            );
        }

        for badge in &card.badges {
            if badge.kind == sidebar::BadgeKind::Docker {
                push_chrome_badge(quads, badge.rect, theme, border_w, badge.border);
            }
        }
    }
    use crate::sidebar_content::SidebarRow;
    let focused = state
        .focused_pane_id()
        .filter(|_| !state.image_preview_selected() && !state.agent_board_visible());
    let rows = &cards.list.rows;
    for (row, rect) in rows[cards.list.visible.clone()]
        .iter()
        .zip(&cards.list.rects)
    {
        if let SidebarRow::Agent(target, ..) = row {
            if Some(target.pane) == focused {
                paint_selected_row(quads, *rect, theme, s);
            }
            let size = 6. * s;
            let center = rect.y + super::text::CHROME_SUB_LINE_HEIGHT_LOGICAL * s * 0.5;
            quads.push(
                QuadInstance::from_xywh(
                    rect.x + 9. * s,
                    center - size * 0.5,
                    size,
                    size,
                    super::badges::inbox_status_color(target.status, theme),
                )
                .rounded(size * 0.5, 0., 0.),
            );
        } else if matches!(row, SidebarRow::Disclosure(..)) {
            quads.push(QuadInstance::from_xywh(
                rect.x,
                rect.y,
                rect.width,
                border_w,
                theme.border_unfocused,
            ));
        }
    }
    let card_quads = first_card_quad..quads.len() as u32;
    if let Some((track, thumb)) = cards.list.scrollbar {
        paint_scrollbar(quads, track, thumb, theme, s);
    }
    if let Some(workspace) = state.active_workspace()
        && !rows.contains(&SidebarRow::RailActions)
    {
        let sections = sidebar::SidebarSections::new(
            workspace,
            sidebar,
            cards.list.new_worktree.bottom(),
            cards.recap.len(),
            s,
        );
        for (y, inset) in [(sections.divider, 0.), (sections.recap_divider, 10. * s)] {
            if let Some(y) = y {
                quads.push(QuadInstance::from_xywh(
                    sidebar.x + inset,
                    y,
                    (sidebar.width - 2. * inset - border_w).max(0.),
                    border_w,
                    theme.border_unfocused,
                ));
            }
        }
    }
    card_quads
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::tests::make_state_with_agent_row;
    use crate::sidebar_content::SidebarContent;
    use daedalus_proto::{AgentState, PaneId};

    #[test]
    fn agent_rail_distinguishes_focus_from_attention() {
        let (mut state, mut layout) = make_state_with_agent_row();
        let focused = state.focused_pane_id().unwrap();
        let summary = &mut state.panes.get_mut(&focused).unwrap().summary;
        summary.agent_state = Some(AgentState::Idle);
        let mut waiting = summary.clone();
        waiting.id = PaneId::new();
        waiting.agent_state = Some(AgentState::WaitingForApproval);
        state.register_pane_preserving_tab(waiting);
        layout.sidebar_content =
            Some(SidebarContent::for_workbench(&state, layout.sidebar.unwrap(), 1., vec![]).into());
        let targets = layout.agent_rail_targets();
        assert_eq!(targets.len(), 2);
        for theme in [
            Theme::dark(),
            Theme::from_preset(crate::theme::ThemeName::DaedalusLight),
        ] {
            let (quads, _) = collect_quads(&state, &layout, &theme, 1200., 800., 1., (8., 19.));
            for (row, target, _) in &targets {
                let active = target.pane == focused;
                let status = if active {
                    theme.status_ok
                } else {
                    theme.status_busy
                };
                assert!(
                    quads
                        .iter()
                        .any(|q| q.rect == [row.x + 9., row.y + 5., 6., 6.]
                            && q.color == status.to_array())
                );
                assert_eq!(
                    quads
                        .iter()
                        .any(|q| q.rect == [row.x, row.y + 1., 2., row.height - 2.]
                            && q.color == theme.border_focused.to_array()),
                    active
                );
            }
        }
    }

    #[test]
    fn split_tabs_underline_only_the_focused_terminal() {
        let (state, mut layout) = make_state_with_agent_row();
        assert!(!state.zoomed());
        let pane = layout
            .panes
            .iter_mut()
            .find(|p| p.role == state.focused_role)
            .unwrap();
        pane.has_split_tabs = true;
        let tabs = crate::layout::session_tabs(pane, 1.);
        let theme = Theme::dark();
        let (quads, _) = collect_quads(&state, &layout, &theme, 1200., 800., 1., (8., 19.));
        for (role, tab) in tabs {
            assert_eq!(
                quads.iter().any(
                    |q| q.rect == [tab.x + 4., tab.bottom() - 2., tab.width - 8., 2.]
                        && q.color == theme.border_focused.to_array()
                ),
                role == state.focused_role
            );
        }
    }
}
