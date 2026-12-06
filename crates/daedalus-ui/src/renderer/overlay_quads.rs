use super::{
    QuadInstance, Rect, Rgba, Theme, WorkspaceLayout, push_control, push_focus_underline,
    selection_background,
};
use crate::layout::overlays::{
    WorktreeListLayout, close_modal_cancel_rect, close_modal_compose_rect,
    close_modal_confirm_rect, close_modal_control_rect, close_modal_dirty_banner_rect,
    close_modal_force_rect, close_modal_metrics, close_modal_worktree_rect,
    close_workspace_modal_rect, modal_choice_box, search_case_box, search_control_rect,
    search_controls, worktree_branch_intents, worktree_button_rects, worktree_content_scale,
    worktree_header, worktree_input_rect,
};
use crate::layout::picker::{action_palette_choices_layout, choice_picker_layout};
use crate::settings::{Control, OutputRow};
use crate::state::{ActiveOverlay, AppState, ConnectionState, WorktreeControl};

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
            6.0 * border_w,
            0.0,
            0.12,
        ),
    );
    quads.push(QuadInstance::new(modal, theme.border_unfocused).rounded(
        6.0 * border_w,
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
    if let Some(panel) = layout.preview_panel(state)
        && let Some(tab) = state.image_preview_tab()
    {
        super::image_preview::draw(quads, panel, &tab.image, theme, s);
    }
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
            if let Some(choices) = state.failure_recipients() {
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
        Some(ActiveOverlay::CloseTerminal) => output.close_terminal(),
        Some(ActiveOverlay::LocalAction) => output.local_action(),
        _ => output.inline(layout),
    }
}

fn push_picker_selection(quads: &mut Vec<QuadInstance>, rect: Rect, theme: &Theme, scale: f32) {
    quads.push(QuadInstance::new(rect, selection_background(theme)));
    quads.push(QuadInstance::from_xywh(
        rect.x,
        rect.y,
        (2.0 * scale).min(rect.width),
        rect.height,
        theme.border_focused,
    ));
}

impl OverlayQuads<'_> {
    fn failure_recipients(&mut self, choices: &crate::state::FailureRecipients) {
        let quads = &mut *self.quads;
        let theme = self.theme;
        let screen = self.screen;
        let s = self.s;
        let border_w = self.border_w;
        let (screen_w, screen_h) = screen;
        let layout = choice_picker_layout(
            screen_w,
            screen_h,
            s,
            choices.agents.len(),
            choices.selected,
            false,
        );
        push_modal_frame(
            quads,
            layout.modal,
            screen,
            theme,
            border_w,
            layout.divider_height(),
        );
        if layout.visible.contains(&choices.selected) {
            push_picker_selection(
                quads,
                layout.row(choices.selected - layout.visible.start),
                theme,
                layout.unit,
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
        let review = &state.setup_review;
        let layout = review.layout(modal, s);
        push_modal_frame(quads, modal, screen, theme, border_w, layout.header.height);
        for &(control, rect) in &layout.controls {
            let Some(visible) = layout.visible_control(control, rect) else {
                continue;
            };
            use crate::setup_review::Control;
            if control == Control::Tool && !review.busy && !review.enabled(control) {
                continue;
            }
            if let Control::Launch(index) = control {
                let square = modal_choice_box(rect, layout.body_unit);
                if let Some(square) = square.intersection(visible) {
                    let accent = if review.enabled(control) {
                        theme.border_focused
                    } else {
                        theme.text_muted
                    };
                    let (fill, edge) = if review.starts_on_open(index) {
                        (accent, accent)
                    } else {
                        (theme.bg_pane, theme.border_unfocused)
                    };
                    push_control(quads, square, fill, edge, border_w, 3. * layout.body_unit);
                }
                if review.focus == control && rect.bottom() <= layout.body.bottom() {
                    push_focus_underline(quads, visible, layout.unit, theme.text_muted);
                }
                continue;
            }
            let primary = control == Control::Open && review.enabled(control);
            let fill = if primary {
                selection_background(theme)
            } else if matches!(control, Control::Command(_)) {
                theme.bg_pane
            } else {
                theme.bg_header
            };
            push_control(
                quads,
                visible,
                fill,
                theme.border_unfocused,
                border_w,
                4.0 * s,
            );
            if review.focus == control
                && (!control.in_body() || rect.bottom() <= layout.body.bottom())
            {
                push_focus_underline(quads, visible, layout.unit, theme.text_muted);
            }
        }
        let footer_border = Rect::new(
            layout.footer.x,
            layout.footer.y - 4. * layout.unit,
            layout.footer.width,
            border_w,
        );
        quads.push(QuadInstance::new(footer_border, theme.border_unfocused));
        if let Some((track, thumb)) = layout.scrollbar {
            super::paint_scrollbar(quads, track, thumb, theme, layout.unit);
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
        let heading = form.title_rect(modal).height;
        push_modal_frame(quads, modal, screen, theme, border_w, heading);
        for (control, rect) in form.controls(modal) {
            use crate::workspace_form::Control as Field;
            let primary = control == Field::Save && form.enabled(control);
            let focused = form.focus == control && form.enabled(control);
            let fill = if primary {
                selection_background(theme)
            } else if matches!(control, Field::Name | Field::Folder) {
                theme.bg_pane
            } else {
                theme.bg_header
            };
            push_control(quads, rect, fill, theme.border_unfocused, border_w, 4.0 * s);
            if focused {
                push_focus_underline(quads, rect, s, theme.text_muted);
            }
        }
        if let Some((track, thumb)) = form.recent_scrollbar(modal) {
            super::paint_scrollbar(quads, track, thumb, theme, s);
        }
    }

    fn settings(&mut self) {
        let state = self.state;
        let theme = self.theme;
        let screen = self.screen;
        let s = self.s;
        let border_w = self.border_w;
        let quads = &mut *self.quads;
        let (screen_w, screen_h) = screen;
        let modal = state.settings.modal_rect(screen_w, screen_h, s);
        let layout = state.settings.layout(modal, s);
        let unit = layout.unit;
        push_modal_frame(quads, modal, screen, theme, border_w, layout.title.height);
        if let Some(level) = state.settings.widget_output_level() {
            let size = 8. * unit;
            let color = match level {
                daedalus_proto::StatusLevel::Info => theme.text_muted,
                _ => super::external_status_color(level, theme),
            };
            let dot = Rect::new(
                layout.section.x + 11. * unit,
                layout.section.y + (layout.section.height - size) / 2.,
                size,
                size,
            );
            quads.push(QuadInstance::new(dot, color).rounded(size / 2., 0., 0.));
        }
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
        if layout.hint.height > 0. || state.settings.widget_editor_page().is_some() {
            quads.push(QuadInstance::new(
                Rect::new(layout.hint.x, layout.hint.y, layout.hint.width, border_w),
                theme.border_unfocused,
            ));
        }
        if let Some((track, thumb)) = layout.scrollbar {
            super::paint_scrollbar(quads, track, thumb, theme, unit);
        }
        for &(_, card) in &layout.element_cards {
            push_control(
                quads,
                card,
                theme.bg_header,
                theme.border_unfocused,
                border_w,
                5. * unit,
            );
        }
        if let Some(preview) = layout.preview
            && let Some(sample) = state.settings.appearance_sample(preview, unit)
        {
            push_control(
                quads,
                preview,
                theme.bg_pane,
                theme.border_unfocused,
                border_w,
                5. * unit,
            );
            super::footer_widget::FooterWidget::appearance_sample(
                &sample.name,
                &sample.display,
                &sample.result,
            )
            .paint(quads, sample.bounds, None, theme, unit);
        }
        if let Some(preview) = &layout.live_widget_preview
            && let Some((name, definition, result)) = state.settings.custom.tested_widget_sample()
        {
            super::footer_widget::FooterWidget::from_definition(
                name,
                Some(definition),
                Some(result),
            )
            .paint_rows(quads, preview.bounds, &preview.rows, theme, unit);
        }
        let mut output_well: Option<Rect> = None;
        for (control, rect) in layout.controls {
            if control == Control::CustomDetail(0) && layout.live_widget_preview.is_some() {
                continue;
            }
            if let Some(checked) = state.settings.checkbox_checked(control) {
                self.settings_checkbox(control, rect, checked, unit);
                continue;
            }
            let output_row = match control {
                Control::CustomDetail(index) => state.settings.output_row(index),
                _ => None,
            };
            if matches!(output_row, Some(OutputRow::Code(_))) {
                let top = output_well.map_or(rect.y, |well| well.y);
                output_well = Some(Rect::new(rect.x, top, rect.width, rect.bottom() - top));
                continue;
            }
            if let Some(well) = output_well.take() {
                self.flush_output_well(well, layout.guidance.bottom(), layout.hint.y, unit);
            }
            if output_row.is_some() || matches!(control, Control::PresetLaunchFailure(_)) {
                continue;
            }
            if control == Control::CloseSettings
                || (control == Control::Cancel && state.settings.is_standalone_output())
            {
                self.settings_close_underline(control, rect, unit);
                continue;
            }
            let widget_choice = matches!(
                control,
                Control::SelectWidget(_) | Control::SelectTemplate(_)
            );
            if control.is_settings_navigation() || widget_choice {
                self.settings_navigation_control(
                    control,
                    rect,
                    widget_choice,
                    layout.rail.is_none(),
                    unit,
                );
                continue;
            }
            if matches!(control, Control::DiagnosticHeading(_))
                || control.status_heading().is_some()
            {
                continue;
            }
            if state.settings.is_widget_report_text(control) {
                continue;
            }
            if state.settings.is_read_only_text(control) {
                if control.element_base() == Control::CustomElementPosition {
                    continue;
                }
                let inset = 11.0 * unit;
                self.quads.push(QuadInstance::from_xywh(
                    rect.x + inset,
                    rect.bottom() - border_w,
                    (rect.width - 2.0 * inset).max(0.0),
                    border_w,
                    theme.border_unfocused,
                ));
                continue;
            }
            self.settings_button(control, rect, unit);
        }
    }

    fn settings_checkbox(&mut self, control: Control, rect: Rect, checked: bool, unit: f32) {
        let quads = &mut *self.quads;
        let state = self.state;
        let theme = self.theme;
        let border_w = self.border_w;
        if control == Control::CustomPin {
            push_control(
                quads,
                rect,
                theme.bg_header,
                theme.border_unfocused,
                border_w,
                4. * unit,
            );
        }
        let mut square = modal_choice_box(rect, unit);
        if control == Control::CustomPin {
            square.x += 9. * unit;
        }
        let (fill, edge) = if checked {
            let accent = if state.settings.enabled(control) {
                theme.border_focused
            } else {
                theme.text_muted
            };
            (accent, accent)
        } else {
            (theme.bg_pane, theme.border_unfocused)
        };
        push_control(quads, square, fill, edge, border_w, 3. * unit);
        if state.settings.focus == control {
            push_focus_underline(quads, rect, unit, theme.text_muted);
        }
    }

    fn flush_output_well(&mut self, well: Rect, guidance_bottom: f32, hint_y: f32, unit: f32) {
        let top = (well.y - 2. * unit).max(guidance_bottom);
        let bottom = (well.bottom() + 2. * unit).min(hint_y);
        push_control(
            self.quads,
            Rect {
                y: top,
                height: bottom - top,
                ..well
            },
            self.theme.bg_pane,
            self.theme.border_unfocused,
            self.border_w,
            4. * unit,
        );
    }

    fn settings_close_underline(&mut self, control: Control, rect: Rect, unit: f32) {
        let state = self.state;
        let s = self.s;
        if state.settings.focus == control {
            let scale = if state.settings.is_runner_output() {
                unit
            } else {
                s
            };
            let underline = Rect::new(
                rect.x + (rect.width - 10. * scale) * 0.5,
                rect.y + rect.height * 0.5 + 9. * scale,
                10. * scale,
                scale,
            );
            self.quads
                .push(QuadInstance::new(underline, self.theme.text_primary));
        }
    }

    fn settings_navigation_control(
        &mut self,
        control: Control,
        rect: Rect,
        widget_choice: bool,
        no_rail: bool,
        unit: f32,
    ) {
        let quads = &mut *self.quads;
        let state = self.state;
        let theme = self.theme;
        let border_w = self.border_w;
        let selected = state.settings.page_selected(control);
        let focused = state.settings.focus == control
            && (widget_choice || state.settings.navigation_focus_visible);
        let fill = if selected {
            selection_background(theme)
        } else if widget_choice {
            theme.bg_pane
        } else if focused {
            theme.bg_header
        } else {
            Rgba::new(0., 0., 0., 0.)
        };
        let border = if selected && no_rail && !widget_choice {
            theme.border_unfocused
        } else {
            Rgba::new(0., 0., 0., 0.)
        };
        push_control(quads, rect, fill, border, border_w, 6. * unit);
        if focused && widget_choice {
            push_focus_underline(quads, rect, unit, theme.text_muted);
        } else if focused {
            quads.push(QuadInstance::from_xywh(
                rect.x + 10. * unit,
                rect.bottom() - 4. * unit,
                12. * unit,
                border_w,
                theme.text_muted,
            ));
        }
        if selected {
            let marker = Rect::new(rect.x, rect.y + unit, 2. * unit, rect.height - 2. * unit);
            quads.push(QuadInstance::new(marker, theme.border_focused).rounded(unit, 0., 0.));
        }
    }

    fn settings_button(&mut self, control: Control, rect: Rect, unit: f32) {
        let quads = &mut *self.quads;
        let state = self.state;
        let theme = self.theme;
        let s = self.s;
        let border_w = self.border_w;
        let primary = control.primary()
            && state.settings.enabled(control)
            && !state.settings_widget_action_pending(control);
        let appearance_choice = control.widget_appearance_group().is_some();
        let selected = state.settings.page_selected(control);
        let border = if appearance_choice && selected {
            theme.border_focused
        } else if primary {
            theme.border_focused.with_alpha(0.42)
        } else {
            theme.border_unfocused.with_alpha(0.7)
        };
        let fill = if primary || selected {
            selection_background(theme)
        } else if control.field_label().is_some() {
            theme.bg_pane
        } else {
            theme.bg_header.with_alpha(0.6)
        };
        push_control(
            quads,
            rect,
            fill,
            border,
            border_w,
            if appearance_choice { 4. * unit } else { 6. * s },
        );
        if state.settings.focus == control {
            let focus_color = if state.settings.widget_exit_prompt().is_some() {
                theme.border_focused
            } else {
                theme.text_muted
            };
            push_focus_underline(quads, rect, unit, focus_color);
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
        let global = overlay == ActiveOverlay::ActionPalette && state.action_palette.global;
        let (layout, selected) = if overlay == ActiveOverlay::ActionPalette {
            (
                action_palette_choices_layout(screen_w, screen_h, s, state),
                state.action_palette.selected_index,
            )
        } else {
            let selected = state.picker.selected_index;
            (
                choice_picker_layout(
                    screen_w,
                    screen_h,
                    s,
                    state.picker.choice_count(),
                    selected,
                    false,
                ),
                selected,
            )
        };
        push_modal_frame(
            quads,
            layout.modal,
            screen,
            theme,
            border_w,
            layout.divider_height(),
        );
        if global {
            let query = layout.query();
            let scale = layout.unit;
            push_control(
                quads,
                query,
                theme.bg_pane,
                theme.border_unfocused,
                border_w,
                4. * scale,
            );
            if state.action_palette.query_focused {
                let inset = 4. * scale;
                quads.push(QuadInstance::from_xywh(
                    query.x + inset,
                    query.bottom() - border_w,
                    (query.width - 2. * inset).max(0.),
                    border_w,
                    theme.text_muted,
                ));
            }
        }

        if let Some(rect) = layout.choice_rect(selected) {
            push_picker_selection(quads, rect, theme, layout.unit);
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

    fn local_action(&mut self) {
        let (modal, [decline, approve]) =
            crate::layout::overlays::local_action_rects(self.screen.0, self.screen.1, self.s);
        let metrics = close_modal_metrics(modal, self.s);
        push_modal_frame(
            self.quads,
            modal,
            self.screen,
            self.theme,
            self.border_w,
            metrics.header(modal).height,
        );
        push_control(
            self.quads,
            decline,
            self.theme.bg_header,
            self.theme.border_unfocused,
            self.border_w,
            4.0 * metrics.scale,
        );
        self.quads.push(
            QuadInstance::new(approve, selection_background(self.theme)).rounded(
                4.0 * metrics.scale,
                0.,
                0.,
            ),
        );
        let focused = if self.state.local_prompt.approve_focused {
            approve
        } else {
            decline
        };
        push_focus_underline(self.quads, focused, metrics.scale, self.theme.text_muted);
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
            metrics.header(modal).height,
        );

        // Dirty worktree warning banner
        if state.close_modal.is_dirty {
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
        if !state.close_modal.compose_teardown_unavailable {
            draw_checkbox(
                compose_rect,
                state.close_modal.compose_down,
                theme.border_focused,
            );
        }

        if let Some(wt_rect) = close_modal_worktree_rect(modal, &state.close_modal, s) {
            draw_checkbox(
                wt_rect,
                state.close_modal.remove_worktree,
                theme.status_busy,
            );
        }

        if let Some(force_rect) = close_modal_force_rect(modal, &state.close_modal, s) {
            draw_checkbox(
                force_rect,
                state.close_modal.force_remove_worktree,
                theme.status_err,
            );
        }

        for rect in [
            close_modal_cancel_rect(modal, s),
            close_modal_confirm_rect(modal, s),
        ] {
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

    fn close_terminal(&mut self) {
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
        let state = &self.state.terminal_close_modal;
        let confirm_enabled = state
            .target
            .is_some_and(|id| self.state.can_close_terminal(id));
        let focused = usize::from(state.confirm_focused && confirm_enabled);
        for (index, rect) in buttons.into_iter().enumerate() {
            push_control(
                self.quads,
                rect,
                self.theme.bg_header,
                self.theme.border_unfocused,
                self.border_w,
                4. * metrics.scale,
            );
            if !state.submitting && index == focused {
                push_focus_underline(self.quads, rect, metrics.scale, self.theme.text_muted);
            }
        }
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
            push_control(
                quads,
                bar,
                theme.picker_bg.with_alpha(1.0),
                theme.border_unfocused,
                border_w,
                5. * s,
            );
            let [_, _, case] = search_controls(bar);
            let ink = if search.case_sensitive {
                theme.border_focused
            } else {
                theme.border_unfocused
            };
            let fill = if search.case_sensitive {
                ink
            } else {
                theme.bg_pane
            };
            push_control(quads, search_case_box(case, s), fill, ink, border_w, 2. * s);
            push_focus_underline(
                quads,
                search_control_rect(bar, search.focused_control()),
                s,
                theme.text_muted,
            );
        }
    }
}
