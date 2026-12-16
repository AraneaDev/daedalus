use super::preview_at;
use crate::{DaedalusApp, agent_coordination::BoardScrollRegion, viewport::ViewportMetrics};
use daedalus_proto::PaneId;
use daedalus_ui::layout::{
    HitTarget, SIDEBAR_ROW_LOGICAL_GAP, SIDEBAR_ROW_LOGICAL_HEIGHT, WorkspaceLayout, hit_test,
    picker::picker_row_stride,
};
use daedalus_ui::state::ActiveOverlay;
use winit::dpi::PhysicalPosition;
use winit::event::MouseScrollDelta;

const WHEEL_SCROLL_LINES: isize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ScrollTarget {
    Presets,
    Settings,
    Recipients,
    LocalApproval,
    Feedback,
    ReleaseNotes,
    WorkspaceRecent,
    CloseGroup,
    WorktreeCheckouts,
    Actions,
    Pane(PaneId),
    TerminalMouse(PaneId),
}

#[derive(Default)]
pub(crate) struct WheelScroll {
    target: Option<ScrollTarget>,
    remainder: f64,
}

fn dominant_scroll_axis(x: f32, y: f32) -> f32 {
    if x.abs() >= y.abs() { x } else { y }
}

/// Vertical wheel distance in logical pixels: `line` per line, physical pixels over `scale`.
fn logical_wheel_distance(delta: MouseScrollDelta, line: f32, scale: f32) -> f32 {
    match delta {
        MouseScrollDelta::LineDelta(_, y) => y * line,
        MouseScrollDelta::PixelDelta(position) => position.y as f32 / scale,
    }
}

impl WheelScroll {
    #[cfg(test)]
    pub(crate) fn has_target(&self) -> bool {
        self.target.is_some()
    }

    pub(super) fn steps(
        &mut self,
        target: ScrollTarget,
        delta: MouseScrollDelta,
        physical_step_height: f32,
    ) -> isize {
        if self.target != Some(target) {
            self.target = Some(target);
            self.remainder = 0.0;
        }
        self.remainder += match delta {
            MouseScrollDelta::LineDelta(_, y) => match target {
                ScrollTarget::Pane(_) => f64::from(y) * WHEEL_SCROLL_LINES as f64,
                _ => f64::from(y),
            },
            MouseScrollDelta::PixelDelta(pos) => pos.y / f64::from(physical_step_height.max(1.0)),
        };
        let whole = self.remainder.trunc();
        self.remainder -= whole;
        whole as isize
    }
}

impl DaedalusApp {
    pub(crate) fn handle_mouse_wheel(&mut self, delta: MouseScrollDelta) {
        self.scroll_at(self.viewport_metrics(), delta);
    }

    fn scroll_overlay(
        &mut self,
        overlay: ActiveOverlay,
        metrics: Option<ViewportMetrics>,
        delta: MouseScrollDelta,
    ) {
        let scale = metrics.map_or(1., |metrics| metrics.scale_factor);
        match overlay {
            ActiveOverlay::Feedback => {
                let steps = self
                    .wheel_scroll
                    .steps(ScrollTarget::Feedback, delta, 19. * scale);
                if steps != 0
                    && let (Some(m), Some(draft)) = (metrics, &mut self.state.feedback)
                {
                    let layout = daedalus_ui::state::feedback::Layout::new(
                        m.size.width as f32,
                        m.size.height as f32,
                        scale,
                    );
                    draft.move_rows(&layout, steps.saturating_neg(), false);
                    self.request_redraw();
                }
            }
            ActiveOverlay::ReleaseNotes => {
                let steps = self
                    .wheel_scroll
                    .steps(ScrollTarget::ReleaseNotes, delta, 19. * scale);
                self.navigate_release_notes(Some(steps.saturating_neg()));
            }
            ActiveOverlay::LocalAction => {
                let steps =
                    self.wheel_scroll
                        .steps(ScrollTarget::LocalApproval, delta, 19. * scale);
                self.scroll_local_prompt(steps.saturating_neg());
            }
            ActiveOverlay::FailureRecipients => {
                if self.state.failure_recipients().is_some() {
                    let steps = self.wheel_scroll.steps(
                        ScrollTarget::Recipients,
                        delta,
                        picker_row_stride(scale),
                    );
                    self.state.advance_failure_recipient(steps.saturating_neg());
                    self.request_redraw();
                }
            }
            ActiveOverlay::CloseWorkspace if self.state.close_modal.group.is_some() => {
                let steps = self
                    .wheel_scroll
                    .steps(ScrollTarget::CloseGroup, delta, 48. * scale);
                if steps != 0 {
                    self.state.close_modal.change_member(steps < 0);
                    self.request_redraw();
                }
            }
            ActiveOverlay::Worktree => {
                let Some(metrics) = metrics else { return };
                let (x, y) = self.pointer.position;
                let list = self.worktree_list_layout(metrics);
                if list.viewport.contains(x, y) {
                    let steps = self.wheel_scroll.steps(
                        ScrollTarget::WorktreeCheckouts,
                        delta,
                        list.row_stride,
                    );
                    if self
                        .state
                        .worktree_modal
                        .scroll_checkouts(steps.saturating_neg(), list.capacity)
                    {
                        self.request_redraw();
                    }
                } else {
                    self.wheel_scroll = WheelScroll::default();
                }
            }
            ActiveOverlay::SetupReview => {
                let Some(metrics) = metrics else { return };
                let (x, y) = self.pointer.position;
                let review = &mut self.state.setup_review;
                let layout = review.layout(metrics.setup_review_modal(), scale);
                let delta = match delta {
                    MouseScrollDelta::LineDelta(_, y) => -y * 36. * scale,
                    MouseScrollDelta::PixelDelta(position) => -position.y as f32,
                };
                if layout.body.contains(x, y) && review.scroll_body(&layout, delta) {
                    self.request_redraw();
                }
            }
            ActiveOverlay::WorkspaceForm => {
                let Some(metrics) = metrics else { return };
                let (x, y) = self.pointer.position;
                let form = &mut self.state.workspace_form;
                let modal =
                    form.modal_rect(metrics.size.width as f32, metrics.size.height as f32, scale);
                if form
                    .recent_viewport(modal)
                    .is_some_and(|viewport| viewport.contains(x, y))
                {
                    let steps = self.wheel_scroll.steps(
                        ScrollTarget::WorkspaceRecent,
                        delta,
                        form.recent_row_height(modal),
                    );
                    if form.scroll_recent(steps.saturating_neg()) {
                        self.request_redraw();
                    }
                } else {
                    self.wheel_scroll = WheelScroll::default();
                }
            }
            ActiveOverlay::Settings => {
                let steps = self
                    .wheel_scroll
                    .steps(ScrollTarget::Settings, delta, 30. * scale);
                if steps != 0
                    && let Some(metrics) = metrics
                {
                    self.state.settings.scroll_at_with_pointer(
                        steps,
                        metrics.size.width as f32,
                        metrics.size.height as f32,
                        scale,
                        Some(self.pointer.position),
                    );
                    self.request_redraw();
                }
            }
            ActiveOverlay::ActionPalette | ActiveOverlay::AgentPicker if metrics.is_some() => {
                let (target, count, selected) = if overlay == ActiveOverlay::AgentPicker {
                    (
                        ScrollTarget::Presets,
                        self.state.picker.choice_count(),
                        &mut self.state.picker.selected_index,
                    )
                } else {
                    (
                        ScrollTarget::Actions,
                        self.state.palette_len(),
                        &mut self.state.action_palette.selected_index,
                    )
                };
                let steps = self
                    .wheel_scroll
                    .steps(target, delta, picker_row_stride(scale));
                let next = selected
                    .saturating_add_signed(steps.saturating_neg())
                    .min(count.saturating_sub(1));
                if next != *selected {
                    *selected = next;
                    self.request_redraw();
                }
            }
            _ => self.wheel_scroll = WheelScroll::default(),
        }
    }

    pub(crate) fn step_terminal_tabs(
        &mut self,
        scroll: daedalus_ui::layout::TerminalTabScroll,
        forward: bool,
    ) {
        let step = if forward { scroll.step } else { -scroll.step };
        self.scroll_terminal_tabs(scroll, scroll.offset + step);
    }

    pub(crate) fn scroll_terminal_tabs(
        &mut self,
        scroll: daedalus_ui::layout::TerminalTabScroll,
        requested: f32,
    ) {
        let offset = requested.clamp(0., scroll.max_offset);
        if offset != scroll.offset {
            self.state.set_terminal_tab_offset(offset);
            self.request_redraw();
        }
    }

    pub(crate) fn scroll_at(&mut self, metrics: Option<ViewportMetrics>, delta: MouseScrollDelta) {
        if let Some(overlay) = self
            .state
            .active_overlay()
            .filter(|overlay| *overlay != ActiveOverlay::Search)
        {
            self.scroll_overlay(overlay, metrics, delta);
            return;
        }
        let Some(metrics) = metrics else {
            return;
        };
        let scale_factor = metrics.scale_factor;
        let (cell_w, cell_h) = metrics.cell;
        let layout = self.layout_for(metrics);
        if self.scroll_board_at(&layout, delta, scale_factor)
            || self.scroll_tabs_at(&layout, delta, scale_factor)
        {
            return;
        }
        if preview_at(&layout, &self.state, self.pointer.position) {
            return;
        }
        if self.scroll_sidebar_at(&layout, delta, scale_factor) {
            return;
        }

        let target = hit_test(
            &layout,
            self.state.workspaces.len(),
            scale_factor,
            cell_w,
            cell_h,
            self.pointer.position.0,
            self.pointer.position.1,
        );
        if let HitTarget::PaneViewport { role, col, row } = target
            && self.report_terminal_wheel(role, (col, row), delta, cell_h)
        {
            return;
        }
        let target_role = match target {
            HitTarget::PaneViewport { role, .. }
            | HitTarget::PaneHeader(role)
            | HitTarget::PaneHeaderAction(role) => Some(role),
            _ => None,
        };

        if let Some(role) = target_role
            && let Some(pane_id) = self.state.pane_id_at(role)
        {
            let speed = self.ui_config.personalization.scroll_speed;
            let delta = match delta {
                MouseScrollDelta::LineDelta(x, y) => MouseScrollDelta::LineDelta(x, y * speed),
                MouseScrollDelta::PixelDelta(mut p) => {
                    p.y *= f64::from(speed);
                    MouseScrollDelta::PixelDelta(p)
                }
            };
            let steps = self
                .wheel_scroll
                .steps(ScrollTarget::Pane(pane_id), delta, cell_h);
            self.scroll_pane(pane_id, steps, layout.pane(role).map(|pane| pane.rows));
        } else {
            self.wheel_scroll = WheelScroll::default();
        }
    }

    /// Scrolls the agent board region under the pointer; false when the pointer is elsewhere.
    fn scroll_board_at(
        &mut self,
        layout: &WorkspaceLayout,
        delta: MouseScrollDelta,
        scale_factor: f32,
    ) -> bool {
        let Some(board) = &layout.agent_board else {
            return false;
        };
        if !board
            .bounds
            .contains(self.pointer.position.0, self.pointer.position.1)
        {
            return false;
        }
        // The region under the pointer scrolls; the drawer covers what is under it.
        let (x, y) = self.pointer.position;
        let region = if board.drawer().is_some_and(|drawer| drawer.contains(x, y)) {
            BoardScrollRegion::Drawer
        } else {
            [
                BoardScrollRegion::NeedsYou,
                BoardScrollRegion::Team,
                BoardScrollRegion::Work,
                BoardScrollRegion::Conversation,
            ]
            .into_iter()
            .find(|region| {
                region.scroll(board).is_some_and(|scroll| {
                    let view = scroll.viewport;
                    // A region's heading sits just above its rows and scrolls them too.
                    x >= view.x
                        && x < view.right()
                        && y >= view.y - 40. * scale_factor
                        && y < view.bottom()
                })
            })
            .unwrap_or(BoardScrollRegion::Work)
        };
        self.wheel_scroll = WheelScroll::default();
        if let Some(scroll) = region.scroll(board) {
            let distance = logical_wheel_distance(delta, 24., scale_factor);
            self.scroll_agent_board(region, scroll, scroll.offset - distance);
        }
        true
    }

    /// Scrolls the terminal tab strip under the pointer along the dominant axis; false
    /// when the pointer is elsewhere.
    fn scroll_tabs_at(
        &mut self,
        layout: &WorkspaceLayout,
        delta: MouseScrollDelta,
        scale_factor: f32,
    ) -> bool {
        let Some(scroll) = layout.terminal_tab_scroll else {
            return false;
        };
        if !scroll
            .viewport
            .contains(self.pointer.position.0, self.pointer.position.1)
        {
            return false;
        }
        let dominant = match delta {
            MouseScrollDelta::LineDelta(x, y) => {
                MouseScrollDelta::LineDelta(0., dominant_scroll_axis(x, y))
            }
            MouseScrollDelta::PixelDelta(position) => {
                MouseScrollDelta::PixelDelta(PhysicalPosition::new(
                    0.,
                    dominant_scroll_axis(position.x as f32, position.y as f32).into(),
                ))
            }
        };
        let distance = logical_wheel_distance(dominant, 32., scale_factor);
        self.wheel_scroll = WheelScroll::default();
        self.scroll_terminal_tabs(scroll, scroll.offset - distance);
        true
    }

    /// Scrolls the sidebar under the pointer; false when the pointer is elsewhere.
    fn scroll_sidebar_at(
        &mut self,
        layout: &WorkspaceLayout,
        delta: MouseScrollDelta,
        scale_factor: f32,
    ) -> bool {
        let Some(list) = layout.sidebar_content.as_ref() else {
            return false;
        };
        if !layout.sidebar.is_some_and(|sidebar| {
            sidebar.contains(self.pointer.position.0, self.pointer.position.1)
        }) {
            return false;
        }
        let distance = logical_wheel_distance(
            delta,
            SIDEBAR_ROW_LOGICAL_HEIGHT + SIDEBAR_ROW_LOGICAL_GAP,
            scale_factor,
        );
        self.wheel_scroll = WheelScroll::default();
        self.scroll_sidebar(list, list.scroll_offset - distance);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BridgeConfig, UiConfig};
    use daedalus_ui::state::AgentPreset;
    use std::path::PathBuf;

    #[test]
    fn wheel_targets_only_the_frontmost_overlay() {
        let profile = tempfile::tempdir().unwrap();
        let mut app = DaedalusApp::new(
            BridgeConfig {
                socket_path: profile.path().join("daemon.sock"),
                auth_token: None,
                initial_dir: PathBuf::new(),
                bootstrap_explicit_dir: false,
                default_agent: AgentPreset::Shell,
                auto_spawn_daemon: false,
            },
            UiConfig::default(),
            None,
            &profile.path().join("config.toml"),
            None,
        );
        let metrics = ViewportMetrics {
            size: (1200, 720).into(),
            scale_factor: 1.,
            cell: (8., 16.),
        };
        let scroll = MouseScrollDelta::LineDelta(0., -1.);
        app.state.settings.open = true;
        app.state.workspace_form.open = true;
        app.scroll_at(Some(metrics), scroll);
        assert!(app.wheel_scroll.target.is_none());

        app.state.workspace_form.open = false;
        app.state.settings.open = false;
        app.state.picker.open = true;
        app.state.action_palette.open = true;
        app.scroll_at(Some(metrics), scroll);
        assert!(app.wheel_scroll.target == Some(ScrollTarget::Actions));
        assert_eq!(app.state.picker.selected_index, 0);
    }

    #[test]
    fn precision_scrolling_moves_by_rendered_rows_and_keeps_fractional_remainders_local() {
        let pane = ScrollTarget::Pane(PaneId::new());
        let other = ScrollTarget::Pane(PaneId::new());
        let pixels = |y| MouseScrollDelta::PixelDelta(winit::dpi::PhysicalPosition::new(0.0, y));
        let mut wheel = WheelScroll::default();

        assert_eq!(wheel.steps(pane, pixels(1.0), 20.0), 0);
        assert_eq!(wheel.steps(pane, pixels(49.0), 20.0), 2);
        assert_eq!(wheel.steps(pane, pixels(-30.0), 20.0), -1);
        assert_eq!(wheel.steps(pane, pixels(19.0), 20.0), 0);
        assert_eq!(wheel.steps(other, pixels(1.0), 20.0), 0);
        assert_eq!(wheel.steps(ScrollTarget::Settings, pixels(60.0), 120.0), 0);
        assert_eq!(wheel.steps(ScrollTarget::Settings, pixels(60.0), 120.0), 1);

        let stride = picker_row_stride(2.0);
        assert_eq!(
            wheel.steps(ScrollTarget::Presets, pixels(stride as f64 / 2.0), stride),
            0
        );
        assert_eq!(
            wheel.steps(ScrollTarget::Actions, pixels(stride as f64 / 2.0), stride),
            0
        );
        assert_eq!(
            wheel.steps(ScrollTarget::Actions, pixels(stride as f64 / 2.0), stride),
            1
        );

        // These independent dialogs must each accumulate their own first complete step.
        for target in [
            ScrollTarget::Settings,
            ScrollTarget::Recipients,
            ScrollTarget::Actions,
        ] {
            assert_eq!(wheel.steps(target, pixels(stride as f64 * 0.75), stride), 0);
        }

        let lines = |y| MouseScrollDelta::LineDelta(0.0, y);
        assert_eq!(wheel.steps(pane, lines(0.25), 20.0), 0);
        assert_eq!(wheel.steps(pane, lines(0.25), 20.0), 1);
        assert_eq!(wheel.steps(other, lines(-1.0), 40.0), -3);
    }
}
