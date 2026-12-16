use super::super::{QuadInstance, Rect, Rgba, push_control, push_focus_underline};
use super::{OverlayQuads, push_modal_frame};
use crate::layout::overlays::{
    close_dialog_rect, close_modal_compose_rect, close_modal_control_rect,
    close_modal_dirty_banner_rect, close_modal_force_rect, close_modal_metrics,
    close_modal_team_worktrees_rect, close_modal_worktree_rect, modal_choice_box,
};
use crate::state::ConnectionState;

impl OverlayQuads<'_> {
    pub(super) fn close_workspace(&mut self) {
        let quads = &mut *self.quads;
        let state = self.state;
        let theme = self.theme;
        let screen = self.screen;
        let s = self.s;
        let border_w = self.border_w;
        let (screen_w, screen_h) = screen;
        let modal = close_dialog_rect(screen_w, screen_h, s, &state.close_modal);
        let metrics = close_modal_metrics(modal, s);
        push_modal_frame(
            quads,
            modal,
            screen,
            theme,
            border_w,
            metrics.header(modal).height,
        );

        // Dirty worktree warning banner
        if !state.close_modal.reviewing_group() && state.close_modal.is_dirty {
            let warn_rect = close_modal_dirty_banner_rect(modal, s);
            quads.push(QuadInstance::new(
                warn_rect,
                theme.status_busy.with_alpha(0.02),
            ));
            quads.push(QuadInstance::from_xywh(
                warn_rect.x,
                warn_rect.y,
                (2. * metrics.scale).min(warn_rect.width),
                warn_rect.height,
                theme.status_busy,
            ));
        }

        let connected = state.connection == ConnectionState::Connected;
        let focused = state
            .close_modal
            .focused_control(connected)
            .and_then(|control| close_modal_control_rect(control, modal, &state.close_modal, s));
        let mut draw_checkbox = |row: Rect, checked: bool, accent: Rgba| {
            let square = modal_choice_box(row, metrics.scale);
            let edge = if checked {
                accent
            } else {
                theme.border_unfocused
            };
            let fill = if checked {
                accent.with_alpha(0.10)
            } else {
                theme.bg_pane
            };
            push_control(quads, square, fill, edge, border_w, 3. * metrics.scale);
            if focused == Some(row) {
                push_focus_underline(quads, row, metrics.scale, theme.text_muted);
            }
        };

        let compose_rect = close_modal_compose_rect(modal, &state.close_modal, s);
        if !state.close_modal.reviewing_group() && !state.close_modal.compose_teardown_unavailable {
            draw_checkbox(
                compose_rect,
                state.close_modal.compose_down,
                theme.border_focused,
            );
        }

        if !state.close_modal.reviewing_group()
            && let Some(wt_rect) = close_modal_worktree_rect(modal, &state.close_modal, s)
        {
            draw_checkbox(
                wt_rect,
                state.close_modal.remove_worktree,
                theme.status_busy,
            );
        }

        if !state.close_modal.reviewing_group()
            && let Some(force_rect) = close_modal_force_rect(modal, &state.close_modal, s)
        {
            draw_checkbox(
                force_rect,
                state.close_modal.force_remove_worktree,
                theme.status_err,
            );
        }

        if let Some(team_rect) = close_modal_team_worktrees_rect(modal, &state.close_modal, s) {
            draw_checkbox(
                team_rect,
                state.close_modal.remove_clean_team_worktrees,
                theme.border_focused,
            );
        }

        use crate::state::CloseWorkspaceControl as Control;
        for control in [
            Control::Cancel,
            Control::Confirm,
            Control::Previous,
            Control::Next,
        ] {
            let Some(rect) = close_modal_control_rect(control, modal, &state.close_modal, s) else {
                continue;
            };
            push_control(
                quads,
                rect,
                theme.bg_header,
                theme.border_unfocused,
                border_w,
                4. * metrics.scale,
            );
            if focused == Some(rect) {
                push_focus_underline(quads, rect, metrics.scale, theme.text_muted);
            }
        }
    }

    pub(super) fn close_terminal(&mut self) {
        let state = &self.state.terminal_close_modal;
        let confirm_enabled = state
            .target
            .is_some_and(|id| self.state.can_close_terminal(id));
        let focused = state.confirm_focused && confirm_enabled;
        self.confirmation(focused, state.submitting);
    }

    pub(super) fn stop_workspace(&mut self) {
        let state = &self.state.stop_workspace_modal;
        let confirm_enabled = state
            .target
            .is_some_and(|id| self.state.can_stop_workspace(id));
        let focused = state.confirm_focused && confirm_enabled;
        self.confirmation(focused, state.submitting);
    }

    /// Frame and Cancel/confirm buttons of a two-button confirmation.
    fn confirmation(&mut self, confirm_focused: bool, submitting: bool) {
        let (modal, buttons) =
            crate::layout::overlays::confirmation_rects(self.screen.0, self.screen.1, self.s);
        let metrics = close_modal_metrics(modal, self.s);
        push_modal_frame(
            self.quads,
            modal,
            self.screen,
            self.theme,
            self.border_w,
            metrics.header(modal).height,
        );
        let focused = usize::from(confirm_focused);
        for (index, rect) in buttons.into_iter().enumerate() {
            push_control(
                self.quads,
                rect,
                self.theme.bg_header,
                self.theme.border_unfocused,
                self.border_w,
                4. * metrics.scale,
            );
            if !submitting && index == focused {
                push_focus_underline(self.quads, rect, metrics.scale, self.theme.text_muted);
            }
        }
    }
}
