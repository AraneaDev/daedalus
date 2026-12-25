use super::{DaedalusApp, ViewportMetrics};
use crate::agent_coordination::BoardScrollRegion;
use daedalus_ui::layout::{Rect, WorkspaceLayout};
use daedalus_ui::state::ActiveOverlay;

fn scrollbar_motion(track: Rect, thumb: Rect, y: f32, grab: Option<f32>) -> (f32, Option<f32>) {
    scrollbar_axis_motion(track.y..track.bottom(), thumb.y..thumb.bottom(), y, grab)
}

fn scrollbar_axis_motion(
    track: std::ops::Range<f32>,
    thumb: std::ops::Range<f32>,
    position: f32,
    grab: Option<f32>,
) -> (f32, Option<f32>) {
    let thumb_length = thumb.end - thumb.start;
    let grab = grab.unwrap_or_else(|| {
        if (thumb.start..=thumb.end).contains(&position) {
            position - thumb.start
        } else {
            thumb_length / 2.
        }
    });
    let travel = track.end - track.start - thumb_length;
    let fraction = (travel > 0.).then_some((position - track.start - grab) / travel);
    (grab, fraction)
}

impl DaedalusApp {
    pub(super) fn drag_terminal_tab_scrollbar(
        &mut self,
        layout: &WorkspaceLayout,
        grab: Option<f32>,
    ) -> bool {
        let (Some(scroll), Some(scope)) =
            (layout.terminal_tab_scroll, self.state.terminal_tab_scope())
        else {
            return false;
        };
        let (track, thumb) = scroll.scrollbar;
        let (x, y) = self.pointer.position;
        if grab.is_none() && !track.contains(x, y) {
            return false;
        }
        let (grab, fraction) =
            scrollbar_axis_motion(track.x..track.right(), thumb.x..thumb.right(), x, grab);
        self.pointer.terminal_tab_scroll_drag = Some((scope, grab));
        if let Some(fraction) = fraction {
            self.scroll_terminal_tabs(scroll, fraction * scroll.max_offset);
        }
        true
    }

    pub(super) fn drag_sidebar_scrollbar(
        &mut self,
        layout: &WorkspaceLayout,
        scale: f32,
        grab: Option<f32>,
    ) -> bool {
        if self
            .state
            .active_overlay()
            .is_some_and(|overlay| overlay != ActiveOverlay::Search)
        {
            return false;
        }
        let Some(list) = layout.sidebar_content.as_ref() else {
            return false;
        };
        let Some((track, thumb)) = list.scrollbar else {
            return false;
        };
        let (x, y) = self.pointer.position;
        if grab.is_none() && !list.scrollbar_hit(x, y, scale) {
            return false;
        }
        let grab = grab.unwrap_or_else(|| {
            if y >= thumb.y && y < thumb.bottom() {
                y - thumb.y
            } else {
                thumb.height / 2.
            }
        });
        self.pointer.sidebar_scroll_drag = Some((self.state.active_workspace_id, grab));
        let travel = track.height - thumb.height;
        if travel > 0. {
            self.scroll_sidebar(list, (y - track.y - grab) / travel * list.max_scroll);
        }
        true
    }

    pub(super) fn drag_settings_scrollbar(
        &mut self,
        metrics: ViewportMetrics,
        drag: Option<(u64, f32)>,
    ) -> bool {
        if self.state.active_overlay() != Some(ActiveOverlay::Settings)
            || drag.is_some_and(|(revision, _)| revision != self.state.settings.revision())
        {
            return false;
        }
        let settings = &mut self.state.settings;
        let dpi = metrics.scale_factor;
        let modal = settings.modal_rect(metrics.size.width as f32, metrics.size.height as f32, dpi);
        let layout = settings.layout(modal, dpi);
        let (x, y) = self.pointer.position;
        let Some((track, thumb)) = layout.scrollbar else {
            return false;
        };
        if drag.is_none() && !layout.scrollbar_hit(x, y) {
            return false;
        }
        let (grab, fraction) = scrollbar_motion(track, thumb, y, drag.map(|(_, grab)| grab));
        if let Some(fraction) = fraction {
            settings.scroll_to_fraction(fraction, &layout, dpi);
        }
        self.pointer.settings_scroll_drag = Some((settings.revision(), grab));
        self.request_redraw();
        true
    }

    pub(super) fn drag_setup_scrollbar(
        &mut self,
        metrics: ViewportMetrics,
        drag: Option<(u64, f32)>,
    ) -> bool {
        if self.state.active_overlay() != Some(ActiveOverlay::SetupReview)
            || drag.is_some_and(|(revision, _)| revision != self.state.setup_review.revision())
        {
            return false;
        }
        let review = &mut self.state.setup_review;
        let dpi = metrics.scale_factor;
        let layout = review.layout(metrics.setup_review_modal(), dpi);
        let Some((track, thumb)) = layout.scrollbar else {
            return false;
        };
        let (x, y) = self.pointer.position;
        if drag.is_none() && !layout.scrollbar_hit(x, y) {
            return false;
        }
        let (grab, fraction) = scrollbar_motion(track, thumb, y, drag.map(|(_, grab)| grab));
        self.pointer.setup_scroll_drag = Some((review.revision(), grab));
        if let Some(fraction) = fraction
            && review.scroll_body_to_fraction(&layout, fraction)
        {
            self.request_redraw();
        }
        true
    }

    pub(super) fn drag_recent_scrollbar(
        &mut self,
        metrics: ViewportMetrics,
        drag: Option<(u64, f32)>,
    ) -> bool {
        if self.state.active_overlay() != Some(ActiveOverlay::WorkspaceForm) {
            return false;
        }
        let form = &mut self.state.workspace_form;
        if drag.is_some_and(|(session, _)| session != form.session()) {
            return false;
        }
        let modal = form.modal_rect(
            metrics.size.width as f32,
            metrics.size.height as f32,
            metrics.scale_factor,
        );
        let Some((track, thumb)) = form.recent_scrollbar(modal) else {
            return false;
        };
        let (x, y) = self.pointer.position;
        if drag.is_none() && !form.recent_scrollbar_hit(modal, x, y) {
            return false;
        }
        let (grab, fraction) = scrollbar_motion(track, thumb, y, drag.map(|(_, grab)| grab));
        if let Some(fraction) = fraction {
            form.scroll_recent_to_fraction(fraction);
        }
        self.pointer.recent_scroll_drag = Some((form.session(), grab));
        self.request_redraw();
        true
    }

    pub(super) fn drag_worktree_scrollbar(
        &mut self,
        metrics: ViewportMetrics,
        drag: Option<(u64, f32)>,
    ) -> bool {
        if self.state.active_overlay() != Some(ActiveOverlay::Worktree) {
            return false;
        }
        let list = self.worktree_list_layout(metrics);
        let worktree = &mut self.state.worktree_modal;
        if drag.is_some_and(|(session, _)| session != worktree.session()) {
            return false;
        }
        let count = worktree.worktrees.len();
        let Some((track, thumb)) = list.scrollbar else {
            return false;
        };
        let (x, y) = self.pointer.position;
        if drag.is_none() && (!list.viewport.contains(x, y) || x < list.row(0).right()) {
            return false;
        }
        let (grab, fraction) = scrollbar_motion(track, thumb, y, drag.map(|(_, grab)| grab));
        if let Some(fraction) = fraction {
            worktree.checkout_scroll = (fraction.clamp(0., 1.)
                * count.saturating_sub(list.capacity) as f32)
                .round() as usize;
        }
        self.pointer.worktree_scroll_drag = Some((worktree.session(), grab));
        self.request_redraw();
        true
    }

    pub(super) fn drag_board_scrollbar(
        &mut self,
        metrics: ViewportMetrics,
        drag: Option<(BoardScrollRegion, f32)>,
    ) -> bool {
        if self.state.active_overlay().is_some()
            || !daedalus_ui::agent_board::is_visible(&self.state)
        {
            return false;
        }
        let Some(board) = self.layout_for(metrics).agent_board else {
            return false;
        };
        let (x, y) = self.pointer.position;
        let gutter = 10. * metrics.scale_factor;
        let Some((region, scroll, track, thumb)) = [
            BoardScrollRegion::Drawer,
            BoardScrollRegion::NeedsYou,
            BoardScrollRegion::Team,
            BoardScrollRegion::Work,
            BoardScrollRegion::Conversation,
        ]
        .into_iter()
        .find_map(|region| {
            let scroll = region.scroll(&board)?;
            let (track, thumb) = scroll.scrollbar?;
            let hit_zone = Rect::new(
                scroll.viewport.right() - gutter,
                track.y,
                gutter,
                track.height,
            );
            drag.map_or_else(|| hit_zone.contains(x, y), |(target, _)| target == region)
                .then_some((region, scroll, track, thumb))
        }) else {
            return false;
        };
        let grab = drag.map_or_else(
            || {
                if y >= thumb.y && y <= thumb.bottom() {
                    y - thumb.y
                } else {
                    thumb.height * 0.5
                }
            },
            |(_, grab)| grab,
        );
        self.pointer.board_scroll_drag = Some((region, grab));
        let travel = track.height - thumb.height;
        if travel > 0. {
            let fraction = ((y - track.y - grab) / travel).clamp(0., 1.);
            self.scroll_agent_board(region, scroll, fraction * scroll.max_offset);
        }
        true
    }
}
