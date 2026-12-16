use super::super::{QuadInstance, Rect, push_control, push_focus_underline, selection_background};
use super::{OverlayQuads, push_modal_frame};
use crate::layout::overlays::{
    WorktreeListLayout, worktree_branch_intents, worktree_button_rects, worktree_content_scale,
    worktree_header, worktree_input_rect, worktree_target_rects,
};
use crate::state::WorktreeControl;

impl OverlayQuads<'_> {
    pub(super) fn worktree(&mut self) {
        let quads = &mut *self.quads;
        let state = self.state;
        let theme = self.theme;
        let screen = self.screen;
        let s = self.s;
        let border_w = self.border_w;
        let (screen_w, screen_h) = screen;
        let worktree = &state.worktree_modal;
        let count = worktree.worktrees.len();
        let (modal, list) =
            WorktreeListLayout::for_view(screen_w, screen_h, s, count, worktree.checkout_scroll);
        let scale = worktree_content_scale(modal, s);
        push_modal_frame(
            quads,
            modal,
            screen,
            theme,
            border_w,
            worktree_header(modal, s).height,
        );

        // Branch input box
        let input_rect = worktree_input_rect(modal, s);
        push_control(
            quads,
            input_rect,
            theme.bg_window,
            if state.worktree_modal.missing_branch() {
                theme.status_err
            } else {
                theme.border_unfocused
            },
            border_w,
            6.0 * s,
        );
        if worktree.focus == WorktreeControl::Branch {
            push_focus_underline(quads, input_rect, scale, theme.text_muted);
        }
        if state.daemon_features.worktree_target {
            for ((control, ..), rect) in worktree
                .target_fields()
                .into_iter()
                .zip(worktree_target_rects(modal, s))
            {
                push_control(
                    quads,
                    rect,
                    theme.bg_window,
                    theme.border_unfocused,
                    border_w,
                    6. * scale,
                );
                if worktree.focus == control {
                    push_focus_underline(quads, rect, scale, theme.text_muted);
                }
            }
        }
        for (intent, rect) in crate::state::WorktreeModalState::BRANCH_INTENTS
            .into_iter()
            .zip(worktree_branch_intents(modal, s))
        {
            let selected = worktree.branch_intent() == intent;
            let radio = Rect::new(
                rect.x + 5. * scale,
                rect.y + (rect.height - 14. * scale) / 2.,
                14. * scale,
                14. * scale,
            );
            let ring = if selected {
                theme.border_focused
            } else {
                theme.text_muted
            };
            quads.push(QuadInstance::new(radio, ring).rounded(7. * scale, border_w, 0.));
            if selected {
                let dot = Rect::new(
                    radio.x + 3. * scale,
                    radio.y + 3. * scale,
                    8. * scale,
                    8. * scale,
                );
                quads.push(QuadInstance::new(dot, ring).rounded(4. * scale, 0., 0.));
                if worktree.focus == WorktreeControl::Intent {
                    push_focus_underline(quads, rect, scale, theme.text_muted);
                }
            }
        }
        if state.daemon_features.worktree_discovery {
            push_control(
                quads,
                list.panel,
                theme.picker_bg,
                theme.border_unfocused,
                border_w,
                5. * s,
            );
            if worktree.discovery_error.is_some() {
                push_control(
                    quads,
                    list.row(0),
                    theme.bg_header,
                    theme.border_unfocused,
                    border_w,
                    5. * s,
                );
                if worktree.focus == WorktreeControl::Checkouts {
                    push_focus_underline(quads, list.row(0), scale, theme.text_muted);
                }
            }
            for index in list.visible.clone() {
                let fill = if count > 1 && index == worktree.worktree_index {
                    selection_background(theme)
                } else {
                    theme.bg_header
                };
                push_control(
                    quads,
                    list.row(index),
                    fill,
                    theme.border_unfocused,
                    border_w,
                    5. * s,
                );
                if worktree.focus == WorktreeControl::Checkouts && index == worktree.worktree_index
                {
                    push_focus_underline(quads, list.row(index), scale, theme.text_muted);
                }
            }
            if let Some((track, thumb)) = list.scrollbar {
                quads.push(QuadInstance::new(track, theme.border_unfocused));
                quads.push(QuadInstance::new(thumb, theme.text_muted.with_alpha(0.65)));
            }
        }
        let (cancel, create) = worktree_button_rects(modal, s);
        push_control(
            quads,
            cancel,
            theme.bg_header,
            theme.border_unfocused,
            border_w,
            6.0 * s,
        );
        let can_create = state.can_create_worktree();
        push_control(
            quads,
            create,
            if can_create {
                selection_background(theme)
            } else {
                theme.bg_header
            },
            if can_create {
                theme.border_focused.with_alpha(0.32)
            } else {
                theme.border_unfocused
            },
            border_w,
            6.0 * s,
        );
        match worktree.focus {
            WorktreeControl::Cancel => push_focus_underline(quads, cancel, scale, theme.text_muted),
            WorktreeControl::Create if can_create => {
                push_focus_underline(quads, create, scale, theme.text_muted)
            }
            _ => {}
        }
    }
}
