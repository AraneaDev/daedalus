use super::{
    QuadInstance, Rect, Rgba, Theme, WorkspaceLayout, push_chrome_badge, push_control,
    push_inner_focus, push_rect_border, selection_background,
};
use crate::layout::overlays::{
    PICKER_HEADER_LOGICAL_HEIGHT, WORKTREE_HEADER_LOGICAL_HEIGHT, action_palette_layout,
    close_modal_cancel_rect, close_modal_compose_rect, close_modal_confirm_rect,
    close_modal_dirty_banner_rect, close_modal_force_rect, close_modal_metrics,
    close_modal_worktree_rect, close_workspace_modal_rect, picker_content_scale, picker_item_rect,
    preset_picker_layout, search_controls, worktree_button_rects, worktree_content_scale,
    worktree_input_rect, worktree_modal_rect,
};
use crate::state::{ActiveOverlay, AppState};

fn push_modal_frame(
    quads: &mut Vec<QuadInstance>,
    modal: Rect,
    screen: (f32, f32),
    theme: &Theme,
    border_w: f32,
    divider_y: f32,
) {
    quads.push(QuadInstance::from_xywh(
        0.0,
        0.0,
        screen.0,
        screen.1,
        Rgba::new(0.0, 0.0, 0.0, 0.55),
    ));
    quads.push(
        QuadInstance::new(modal, theme.picker_bg.with_alpha(1.0)).rounded(
            10.0 * border_w,
            0.0,
            0.12,
        ),
    );
    quads.push(QuadInstance::new(modal, theme.border_unfocused).rounded(
        10.0 * border_w,
        border_w,
        0.0,
    ));
    quads.push(QuadInstance::from_xywh(
        modal.x + border_w,
        modal.y + divider_y,
        (modal.width - 2.0 * border_w).max(0.0),
        border_w,
        theme.border_unfocused,
    ));
}

struct OverlayQuads<'a> {
    quads: &'a mut Vec<QuadInstance>,
    state: &'a AppState,
    theme: &'a Theme,
    screen: (f32, f32),
    s: f32,
    border_w: f32,
}

pub(super) fn collect_overlay_quads(
    quads: &mut Vec<QuadInstance>,
    state: &AppState,
    layout: &WorkspaceLayout,
    theme: &Theme,
    screen: (f32, f32),
    s: f32,
    border_w: f32,
) {
    let mut output = OverlayQuads {
        quads,
        state,
        theme,
        screen,
        s,
        border_w,
    };
    match state.active_overlay() {
        Some(ActiveOverlay::FailureRecipients) => {
            if let Some(choices) = &state.failure_recipients {
                output.failure_recipients(choices);
            } else {
                output.inline(layout);
            }
        }
        Some(ActiveOverlay::SetupReview) => output.setup_review(),
        Some(ActiveOverlay::WorkspaceForm) => output.workspace_form(),
        Some(ActiveOverlay::Settings) => output.settings(),
        Some(overlay @ (ActiveOverlay::ActionPalette | ActiveOverlay::AgentPicker)) => {
            output.picker(overlay)
        }
        Some(ActiveOverlay::Worktree) => output.worktree(),
        Some(ActiveOverlay::CloseWorkspace) => output.close_workspace(),
        Some(ActiveOverlay::LocalAction) => output.local_action(),
        _ => output.inline(layout),
    }
}

impl OverlayQuads<'_> {
    fn failure_recipients(&mut self, choices: &crate::state::FailureRecipients) {
        let quads = &mut *self.quads;
        let theme = self.theme;
        let screen = self.screen;
        let s = self.s;
        let border_w = self.border_w;
        let (screen_w, screen_h) = screen;
        let (modal, visible) = action_palette_layout(
            screen_w,
            screen_h,
            s,
            choices.agents.len(),
            choices.selected,
        );
        push_modal_frame(
            quads,
            modal,
            screen,
            theme,
            border_w,
            (PICKER_HEADER_LOGICAL_HEIGHT - 4.0) * picker_content_scale(modal, s),
        );
        if visible.contains(&choices.selected) {
            push_chrome_badge(
                quads,
                picker_item_rect(modal, choices.selected - visible.start, s),
                theme,
                border_w,
                theme.border_focused,
            );
        }
    }

    fn setup_review(&mut self) {
        let quads = &mut *self.quads;
        let state = self.state;
        let theme = self.theme;
        let screen = self.screen;
        let s = self.s;
        let border_w = self.border_w;
        let (screen_w, screen_h) = screen;
        let modal = crate::setup_review::modal_rect(screen_w, screen_h, s);
        push_modal_frame(quads, modal, screen, theme, border_w, modal.height * 0.14);
        for (control, rect) in state.setup_review.controls(modal) {
            if control == crate::setup_review::Control::Tool
                && !state.setup_review.busy
                && !state.setup_review.enabled(control)
            {
                continue;
            }
            let border = if state.setup_review.focus == control {
                theme.border_focused
            } else {
                theme.border_unfocused
            };
            let fill = if control == crate::setup_review::Control::Open
                && state.setup_review.enabled(control)
            {
                theme.border_focused
            } else {
                theme.bg_header
            };
            push_control(quads, rect, fill, border, border_w, 6.0 * s);
            if control == crate::setup_review::Control::Open && state.setup_review.focus == control
            {
                push_inner_focus(quads, rect, border_w, theme.bg_window);
            }
        }
    }

    fn workspace_form(&mut self) {
        let quads = &mut *self.quads;
        let state = self.state;
        let theme = self.theme;
        let screen = self.screen;
        let s = self.s;
        let border_w = self.border_w;
        let (screen_w, screen_h) = screen;
        let form = &state.workspace_form;
        let modal = form.modal_rect(screen_w, screen_h, s);
        let heading = form
            .recent_heading(modal)
            .map_or(36. * s, |band| band.height * 0.9);
        push_modal_frame(quads, modal, screen, theme, border_w, heading);
        if form.recent_heading(modal).is_some() {
            // Separates the recent list from the new-project form below it.
            let area = form.form_area(modal);
            quads.push(QuadInstance::from_xywh(
                modal.x + border_w,
                area.y,
                (modal.width - 2.0 * border_w).max(0.0),
                border_w,
                theme.border_unfocused,
            ));
        }
        for (control, rect) in form.controls(modal) {
            let field = Rect::new(
                rect.x + 2. * s,
                rect.y + 2. * s,
                (rect.width - 4. * s).max(0.),
                (rect.height - 4. * s).max(0.),
            );
            let border = if state.workspace_form.focus == control {
                theme.border_focused
            } else {
                theme.border_unfocused
            };
            push_chrome_badge(quads, field, theme, border_w, border);
        }
    }

    fn settings(&mut self) {
        let quads = &mut *self.quads;
        let state = self.state;
        let theme = self.theme;
        let screen = self.screen;
        let s = self.s;
        let border_w = self.border_w;
        let (screen_w, screen_h) = screen;
        let modal = state.settings.modal_rect(screen_w, screen_h, s);
        let layout = state.settings.layout(modal, s);
        let unit = layout.unit;
        push_modal_frame(quads, modal, screen, theme, border_w, 54. * unit);
        if let Some(rail) = layout.rail {
            quads.push(
                QuadInstance::new(rail, theme.bg_pane.with_alpha(0.83)).rounded(8. * unit, 0., 0.),
            );
            quads.push(QuadInstance::new(rail, theme.border_unfocused).rounded(
                8. * unit,
                border_w,
                0.,
            ));
        }
        quads.push(QuadInstance::new(
            Rect::new(layout.hint.x, layout.hint.y, layout.hint.width, border_w),
            theme.border_unfocused,
        ));
        if let Some((track, thumb)) = layout.scrollbar {
            quads.push(QuadInstance::new(track, theme.bg_pane));
            quads.push(QuadInstance::new(thumb, theme.border_unfocused).rounded(unit, 0., 0.));
        }
        if let Some(sample) = layout
            .preview
            .and_then(|preview| state.settings.appearance_sample(preview, unit))
        {
            super::footer_widget::FooterWidget::appearance_sample(
                &sample.result.label,
                &sample.display,
                &sample.result,
            )
            .paint(quads, sample.bounds, None, theme, unit);
        }
        for (control, rect) in layout.controls {
            if control.is_settings_navigation() {
                let selected = state.settings.page_selected(control);
                let focused = state.settings.focus == control;
                if layout.rail.is_some() && control == crate::settings::Control::AgentDispatch {
                    quads.push(QuadInstance::from_xywh(
                        rect.x,
                        rect.y - 9. * unit,
                        rect.width,
                        border_w,
                        theme.border_unfocused,
                    ));
                }
                let fill = if selected {
                    selection_background(theme)
                } else if layout.rail.is_none() || focused {
                    theme.bg_header
                } else {
                    Rgba::new(0., 0., 0., 0.)
                };
                let border = if focused {
                    theme.border_focused
                } else if layout.rail.is_none() {
                    theme.border_unfocused
                } else {
                    Rgba::new(0., 0., 0., 0.)
                };
                push_control(quads, rect, fill, border, border_w, 6. * unit);
                if selected {
                    let marker = if layout.rail.is_some() {
                        Rect::new(rect.x, rect.y + unit, 2. * unit, rect.height - 2. * unit)
                    } else {
                        Rect::new(
                            rect.x + 8. * unit,
                            rect.bottom() - 4. * unit,
                            rect.width - 16. * unit,
                            2. * unit,
                        )
                    };
                    quads.push(
                        QuadInstance::new(marker, theme.border_focused).rounded(unit, 0., 0.),
                    );
                }
                continue;
            }
            if state.settings.is_read_only_text(control) {
                let inset = 11.0 * unit;
                quads.push(QuadInstance::from_xywh(
                    rect.x + inset,
                    rect.bottom() - border_w,
                    (rect.width - 2.0 * inset).max(0.0),
                    border_w,
                    theme.border_unfocused,
                ));
                continue;
            }
            let field = Rect::new(rect.x, rect.y, rect.width, rect.height);
            let primary = control.primary() && state.settings.enabled(control);
            let border = if state.settings.focus == control {
                theme.border_focused
            } else if primary {
                theme.border_focused.with_alpha(0.42)
            } else {
                theme.border_unfocused.with_alpha(0.7)
            };
            let fill = if primary || state.settings.page_selected(control) {
                selection_background(theme)
            } else if control.field_label().is_some() {
                theme.bg_pane
            } else {
                theme.bg_header.with_alpha(0.6)
            };
            push_control(quads, field, fill, border, border_w, 6.0 * s);
        }
    }

    fn picker(&mut self, overlay: ActiveOverlay) {
        let quads = &mut *self.quads;
        let state = self.state;
        let theme = self.theme;
        let screen = self.screen;
        let s = self.s;
        let border_w = self.border_w;
        let (screen_w, screen_h) = screen;
        let (modal, selected) = if overlay == ActiveOverlay::ActionPalette {
            let idx = state.action_palette.selected_index;
            let (modal, visible) =
                action_palette_layout(screen_w, screen_h, s, state.palette_len(), idx);
            (modal, visible.contains(&idx).then(|| idx - visible.start))
        } else {
            let idx = state.picker.selected_index;
            let (modal, visible) = preset_picker_layout(screen_w, screen_h, s, idx);
            (modal, visible.contains(&idx).then(|| idx - visible.start))
        };
        push_modal_frame(
            quads,
            modal,
            screen,
            theme,
            border_w,
            (PICKER_HEADER_LOGICAL_HEIGHT - 4.0) * picker_content_scale(modal, s),
        );

        // Selected row highlight
        if let Some(selected) = selected {
            let selected_rect = picker_item_rect(modal, selected, s);
            if overlay == ActiveOverlay::ActionPalette && state.action_palette.global {
                quads.push(QuadInstance::new(
                    selected_rect,
                    selection_background(theme),
                ));
                quads.push(QuadInstance::from_xywh(
                    selected_rect.x,
                    selected_rect.y,
                    2.0 * s,
                    selected_rect.height,
                    theme.border_focused,
                ));
            } else {
                push_chrome_badge(quads, selected_rect, theme, border_w, theme.border_focused);
            }
        }
    }

    fn worktree(&mut self) {
        let quads = &mut *self.quads;
        let state = self.state;
        let theme = self.theme;
        let screen = self.screen;
        let s = self.s;
        let border_w = self.border_w;
        let (screen_w, screen_h) = screen;
        let modal = worktree_modal_rect(screen_w, screen_h, s);
        push_modal_frame(
            quads,
            modal,
            screen,
            theme,
            border_w,
            (WORKTREE_HEADER_LOGICAL_HEIGHT - 2.0) * worktree_content_scale(modal, s),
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
                theme.border_focused
            },
            border_w,
            6.0 * s,
        );
        if state.worktree_discovery_supported {
            let worktree = &state.worktree_modal;
            let browse = worktree.worktrees.len() > 1;
            let page = worktree.selected_worktree().is_some() || worktree.discovery_error.is_some();
            let [previous, item, next] =
                crate::layout::overlays::worktree_discovery_rects(modal, s);
            for (rect, visible) in [(previous, browse), (item, page), (next, browse)] {
                if visible {
                    push_control(
                        quads,
                        rect,
                        theme.bg_header,
                        theme.border_unfocused,
                        border_w,
                        5. * s,
                    );
                }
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
                theme.border_focused
            } else {
                theme.bg_header
            },
            if can_create {
                theme.border_focused
            } else {
                theme.border_unfocused
            },
            border_w,
            6.0 * s,
        );
    }

    fn local_action(&mut self) {
        let (modal, [decline, _]) =
            crate::layout::overlays::local_action_rects(self.screen.0, self.screen.1, self.s);
        let header = close_modal_metrics(modal, self.s);
        push_modal_frame(
            self.quads,
            modal,
            self.screen,
            self.theme,
            self.border_w,
            (header.header_height - 2.0) * header.scale,
        );
        push_control(
            self.quads,
            decline,
            self.theme.bg_header,
            self.theme.border_unfocused,
            self.border_w,
            4.0 * header.scale,
        );
    }

    fn close_workspace(&mut self) {
        let quads = &mut *self.quads;
        let state = self.state;
        let theme = self.theme;
        let screen = self.screen;
        let s = self.s;
        let border_w = self.border_w;
        let (screen_w, screen_h) = screen;
        let modal = close_workspace_modal_rect(screen_w, screen_h, s);
        let metrics = close_modal_metrics(modal, s);
        push_modal_frame(
            quads,
            modal,
            screen,
            theme,
            border_w,
            (metrics.header_height - 2.0) * metrics.scale,
        );

        // Dirty worktree warning banner
        if state.close_modal.is_dirty {
            let warn_rect = close_modal_dirty_banner_rect(modal, s);
            push_chrome_badge(quads, warn_rect, theme, border_w, theme.status_busy);
        }

        // Interactive checkbox rows
        let mut draw_checkbox_row = |rect: Rect, checked: bool, accent: Rgba| {
            let border = if checked {
                accent
            } else {
                theme.border_unfocused
            };
            push_chrome_badge(quads, rect, theme, border_w, border);
        };

        let compose_rect = close_modal_compose_rect(modal, &state.close_modal, s);
        if !state.close_modal.compose_teardown_unavailable {
            draw_checkbox_row(
                compose_rect,
                state.close_modal.compose_down,
                theme.border_focused,
            );
        }

        if let Some(wt_rect) = close_modal_worktree_rect(modal, &state.close_modal, s) {
            draw_checkbox_row(
                wt_rect,
                state.close_modal.remove_worktree,
                theme.status_busy,
            );
        }

        if let Some(force_rect) = close_modal_force_rect(modal, &state.close_modal, s) {
            draw_checkbox_row(
                force_rect,
                state.close_modal.force_remove_worktree,
                theme.status_err,
            );
        }

        // Cancel & Confirm buttons
        let cancel_rect = close_modal_cancel_rect(modal, s);
        quads.push(QuadInstance::new(cancel_rect, theme.bg_header));
        push_rect_border(quads, cancel_rect, border_w, theme.border_unfocused);

        let confirm_rect = close_modal_confirm_rect(modal, s);
        let confirm_accent = if state.close_modal.remove_worktree {
            theme.status_err
        } else {
            theme.border_focused
        };
        push_chrome_badge(quads, confirm_rect, theme, border_w, confirm_accent);
    }

    fn inline(&mut self, layout: &WorkspaceLayout) {
        let Self {
            quads,
            state,
            theme,
            s,
            border_w,
            ..
        } = self;
        let (s, border_w) = (*s, *border_w);
        if let Some(ref search) = state.search
            && let Some(bar) = layout.terminal_search_bar(state, s)
        {
            quads.push(QuadInstance::new(bar, theme.picker_bg.with_alpha(1.0)));
            for (idx, rect) in search_controls(bar).into_iter().enumerate() {
                let border = if idx == 2 && search.case_sensitive {
                    theme.border_focused
                } else {
                    theme.border_unfocused
                };
                push_rect_border(quads, rect, border_w, border);
            }
            push_rect_border(quads, bar, border_w, theme.border_focused);
        } else if let Some(panel) = layout.preview_panel(state, s)
            && let Some((_, image)) = &state.image_preview
        {
            super::image_preview::draw(quads, panel, image, theme, s, border_w);
        } else if let Some(button) = layout.preview_button(state, s) {
            push_chrome_badge(quads, button, theme, border_w, theme.border_focused);
        }
    }
}
