use super::{
    AppState, CHROME_LINE_HEIGHT_LOGICAL, CHROME_SUB_FONT_SIZE_LOGICAL,
    CHROME_SUB_LINE_HEIGHT_LOGICAL, ChromeLineSpec, ChromeText, Rect, TextRenderer, Theme,
};
use crate::layout::overlays::{
    close_dialog_rect, close_modal_cancel_rect, close_modal_compose_rect, close_modal_confirm_rect,
    close_modal_dirty_banner_rect, close_modal_force_rect, close_modal_impact_rect,
    close_modal_metrics, close_modal_team_rows, close_modal_worktree_rect, modal_choice_box,
};
use crate::renderer::workbench_icons::WorkbenchIcon;
use crate::theme;

impl TextRenderer {
    pub(super) fn build_close_modal_items(
        &mut self,
        state: &AppState,
        theme: &Theme,
        screen_w: f32,
        screen_h: f32,
    ) {
        let s = self.scale_factor;
        let cm = &state.close_modal;
        let modal = close_dialog_rect(screen_w, screen_h, s, cm);

        let metrics = close_modal_metrics(modal, s);
        let dpi = s;
        let s = metrics.scale;
        let font_scale = s / dpi;
        self.push_dialog_title(
            if cm.group.is_some() {
                "Close workspace group?"
            } else {
                "Close workspace?"
            },
            WorkbenchIcon::Close,
            metrics.header(modal),
            theme.text_primary,
            0.,
        );

        let inset = if metrics.compact { 8. } else { 16. } * s;
        let line = if metrics.compact { 12. } else { 16. };
        let left = modal.x + inset;
        let top = metrics.header(modal).bottom() + if metrics.compact { 0. } else { 8. } * s;
        let width = (modal.width - 2. * inset).max(0.);
        if cm.reviewing_group() {
            use crate::state::CloseWorkspaceControl as Control;
            let connected = state.connection == crate::state::ConnectionState::Connected;
            let pitch = if metrics.compact { 17. } else { 23. } * s;
            let mut lines = cm.group_lines();
            if let Some(path) = lines.get_mut(1) {
                // Keep the checkout name visible even under a long common parent.
                let columns = (width / (if metrics.compact { 6.5 } else { 8.5 } * s)) as usize;
                *path = super::truncate_left_with_ellipsis(path, columns);
            }
            for (index, text) in lines.iter().enumerate() {
                let y = top + index as f32 * pitch;
                self.push_modal_line(ChromeLineSpec {
                    text,
                    left,
                    top: y,
                    max_w: width,
                    bounds: Rect::new(left, y, width, pitch),
                    font_size_logical: if metrics.compact { 10. } else { 13. } * font_scale,
                    line_height_logical: 16. * font_scale,
                    color: if index == 2 {
                        theme.status_busy
                    } else {
                        theme.text_primary
                    },
                    bold: index == 0,
                });
            }
            for (control, label) in [(Control::Previous, "Previous"), (Control::Next, "Next")] {
                if let Some(rect) =
                    crate::layout::overlays::close_modal_control_rect(control, modal, cm, dpi)
                {
                    self.push_modal_button(ChromeLineSpec {
                        text: label,
                        left: rect.x,
                        top: rect.y + (rect.height - 16. * s) * 0.5,
                        max_w: rect.width,
                        bounds: rect,
                        font_size_logical: 12. * font_scale,
                        line_height_logical: 16. * font_scale,
                        color: if control.enabled(cm, connected) {
                            theme.text_primary
                        } else {
                            theme.text_muted
                        },
                        bold: false,
                    });
                }
            }
            self.close_workspace_footer(state, theme, modal);
            return;
        }
        self.push_modal_line(ChromeLineSpec {
            text: &cm.workspace_name,
            left,
            top,
            max_w: width,
            bounds: Rect::new(left, top, width, line * s),
            font_size_logical: if metrics.compact { 11. } else { 14. } * font_scale,
            line_height_logical: line * font_scale,
            color: theme.text_primary,
            bold: false,
        });
        let context = cm.target_context();
        if !context.is_empty() {
            let branch_top = top + line * s;
            if let Some(item) = self.build_chrome_text_in_family(
                ChromeLineSpec {
                    text: &context,
                    left,
                    top: branch_top,
                    max_w: width,
                    bounds: Rect::new(left, branch_top, width, line * s),
                    font_size_logical: if metrics.compact { 10. } else { 12. } * font_scale,
                    line_height_logical: line * font_scale,
                    color: theme.branch_accent.unwrap_or(theme.text_muted),
                    bold: false,
                },
                ChromeText::START,
                glyphon::Family::Monospace,
            ) {
                self.modal_items.push(item);
            }
        }

        let impact = close_modal_impact_rect(modal, dpi);
        self.push_modal_line(ChromeLineSpec {
            text: &cm.impact(),
            left: impact.x,
            top: impact.y,
            max_w: impact.width,
            bounds: impact,
            font_size_logical: if metrics.compact { 11. } else { 12. } * font_scale,
            line_height_logical: 16. * font_scale,
            color: theme.text_muted,
            bold: false,
        });

        if cm.is_dirty {
            let warn_rect = close_modal_dirty_banner_rect(modal, dpi);
            self.push_modal_line(ChromeLineSpec {
                text: state
                    .close_workspace_feedback()
                    .unwrap_or(if metrics.compact {
                        "Uncommitted changes"
                    } else {
                        "Worktree has uncommitted changes"
                    }),
                left: warn_rect.x + 10.0 * s,
                top: warn_rect.y + (warn_rect.height - CHROME_SUB_LINE_HEIGHT_LOGICAL * s) * 0.5,
                max_w: (warn_rect.width - 20.0 * s).max(1.0),
                bounds: warn_rect,
                font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL * font_scale,
                line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL * font_scale,
                color: theme.status_busy,
                bold: false,
            });
        }

        let mut push_checkbox_text =
            |rect: Rect, checked: Option<bool>, label: &str, color: theme::Rgba| {
                let left = if let Some(checked) = checked {
                    let square = modal_choice_box(rect, s);
                    if checked {
                        self.push_modal_button(ChromeLineSpec {
                            text: "✓",
                            left: square.x,
                            top: square.y,
                            max_w: square.width,
                            bounds: square,
                            font_size_logical: 12. * font_scale,
                            line_height_logical: 16. * font_scale,
                            color,
                            bold: false,
                        });
                    }
                    square.right() + 8. * s
                } else {
                    rect.x
                };
                self.push_modal_line(ChromeLineSpec {
                    text: label,
                    left,
                    top: rect.y + (rect.height - 16. * s) * 0.5,
                    max_w: (rect.right() - left).max(0.),
                    bounds: rect,
                    font_size_logical: super::MODAL_BUTTON_FONT_SIZE_LOGICAL * font_scale,
                    line_height_logical: 16. * font_scale,
                    color: if checked.is_some() {
                        theme.text_primary
                    } else {
                        color
                    },
                    bold: false,
                });
            };

        let compose_rect = close_modal_compose_rect(modal, cm, dpi);
        push_checkbox_text(
            compose_rect,
            (!cm.compose_teardown_unavailable).then_some(cm.compose_down),
            if !cm.compose_teardown_unavailable {
                "Stop Compose services (c)"
            } else {
                "Compose teardown unavailable"
            },
            if cm.compose_down {
                theme.text_primary
            } else {
                theme.text_muted
            },
        );

        if let Some(wt_rect) = close_modal_worktree_rect(modal, cm, dpi) {
            push_checkbox_text(
                wt_rect,
                Some(cm.remove_worktree),
                "Remove Git worktree (w)",
                if cm.remove_worktree {
                    theme.status_busy
                } else {
                    theme.text_muted
                },
            );
        }

        if let Some(force_rect) = close_modal_force_rect(modal, cm, dpi) {
            push_checkbox_text(
                force_rect,
                Some(cm.force_remove_worktree),
                if metrics.compact {
                    "Force removal (f)"
                } else {
                    "Force remove dirty worktree (f)"
                },
                if cm.force_remove_worktree {
                    theme.status_err
                } else {
                    theme.text_muted
                },
            );
        }

        // The team: that it stops first, its clean worktrees, and the ones kept.
        for (rect, text, checkbox) in close_modal_team_rows(modal, cm, dpi) {
            push_checkbox_text(
                rect,
                checkbox.then_some(cm.remove_clean_team_worktrees),
                &text,
                theme.text_muted,
            );
        }

        self.close_workspace_footer(state, theme, modal);
    }

    fn close_workspace_footer(&mut self, state: &AppState, theme: &Theme, modal: Rect) {
        let cm = &state.close_modal;
        let dpi = self.scale_factor;
        let metrics = close_modal_metrics(modal, dpi);
        let s = metrics.scale;
        let font_scale = s / dpi;
        let button_pad = if metrics.compact { 5.0 } else { 12.0 } * s;
        let cancel_rect = close_modal_cancel_rect(modal, dpi);
        self.push_modal_button(ChromeLineSpec {
            text: if metrics.compact {
                "Cancel (Esc)"
            } else {
                "Cancel"
            },
            left: cancel_rect.x + button_pad,
            top: cancel_rect.y + (cancel_rect.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
            max_w: (cancel_rect.width - 2.0 * button_pad).max(1.0),
            bounds: cancel_rect,
            font_size_logical: super::MODAL_BUTTON_FONT_SIZE_LOGICAL * font_scale,
            line_height_logical: CHROME_LINE_HEIGHT_LOGICAL * font_scale,
            color: theme.text_primary,
            bold: false,
        });

        let confirm_rect = close_modal_confirm_rect(modal, dpi);
        self.modal_icon_button(
            if cm.submitting {
                "Closing…"
            } else if state.connection != crate::state::ConnectionState::Connected {
                "Reconnect to close"
            } else if cm.group_read.is_some() {
                "Checking…"
            } else if cm.group.is_some() {
                "Close group"
            } else if metrics.compact {
                "Close"
            } else {
                "Close workspace"
            },
            confirm_rect,
            WorkbenchIcon::Close,
            s,
            if cm.reviewing_group()
                && !crate::state::CloseWorkspaceControl::Confirm.enabled(cm, true)
            {
                theme.text_muted
            } else {
                theme.status_err
            },
        );

        if metrics.compact || cm.submitting {
            return;
        }
        self.push_modal_line(ChromeLineSpec {
            text: "Tab to move · Enter to select · Esc to cancel",
            left: modal.x + 16.0 * s,
            top: modal.bottom() - 20.0 * s,
            max_w: (modal.width - 32.0 * s).max(1.0),
            bounds: modal,
            font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL * font_scale,
            line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL * font_scale,
            color: theme.text_muted,
            bold: false,
        });
    }

    pub(super) fn build_close_terminal_items(
        &mut self,
        state: &AppState,
        theme: &Theme,
        width: f32,
        height: f32,
    ) {
        let close = &state.terminal_close_modal;
        let lines = std::iter::once((state.closing_terminal_notice().to_owned(), theme.text_muted))
            .chain(
                state
                    .closing_terminal_label()
                    .map(|label| (label, theme.text_primary)),
            )
            .chain(submission_line(close.submission_status(), theme))
            .collect();
        self.build_confirmation_items(
            theme,
            (width, height),
            Confirmation {
                title: "Close terminal?",
                title_icon: WorkbenchIcon::Close,
                lines,
                confirm: "Close terminal",
                confirm_icon: WorkbenchIcon::Close,
                enabled: !close.submitting
                    && close.target.is_some_and(|id| state.can_close_terminal(id)),
            },
        );
    }

    pub(super) fn build_stop_workspace_items(
        &mut self,
        state: &AppState,
        theme: &Theme,
        width: f32,
        height: f32,
    ) {
        let modal = &state.stop_workspace_modal;
        let title = state
            .stopping_workspace_title()
            .unwrap_or_else(|| "Stop workspace?".into());
        let lines = state
            .stopping_workspace_notice()
            .map(|notice| (notice, theme.text_muted))
            .into_iter()
            .chain(submission_line(modal.submission_status(), theme))
            .collect();
        self.build_confirmation_items(
            theme,
            (width, height),
            Confirmation {
                title: &title,
                title_icon: WorkbenchIcon::Interrupt,
                lines,
                confirm: "Stop workspace",
                confirm_icon: WorkbenchIcon::Interrupt,
                enabled: !modal.submitting
                    && modal.target.is_some_and(|id| state.can_stop_workspace(id)),
            },
        );
    }

    /// A two-button confirmation: title, wrapped lines, then Cancel and a destructive
    /// confirm button.
    fn build_confirmation_items(
        &mut self,
        theme: &Theme,
        (width, height): (f32, f32),
        dialog: Confirmation<'_>,
    ) {
        let (modal, [cancel, confirm]) =
            crate::layout::overlays::confirmation_rects(width, height, self.scale_factor);
        let metrics = close_modal_metrics(modal, self.scale_factor);
        let s = metrics.scale;
        let font_scale = s / self.scale_factor;
        let inset = if metrics.compact { 8. } else { 16. } * s;
        self.push_dialog_title(
            dialog.title,
            dialog.title_icon,
            metrics.header(modal),
            theme.text_primary,
            0.,
        );
        let content_top = metrics.header(modal).bottom() + 8. * s;
        let content = Rect::new(
            modal.x + inset,
            content_top,
            (modal.width - 2. * inset).max(0.),
            (cancel.y - content_top - 5. * s).max(0.),
        );
        let line = 16. * s;
        let mut top = content.y;
        for (text, color) in dialog.lines {
            if let Some(item) = self.build_chrome_text(
                ChromeLineSpec {
                    text: &text,
                    top,
                    left: content.x,
                    max_w: content.width,
                    bounds: Rect::new(
                        content.x,
                        top,
                        content.width,
                        (content.bottom() - top).max(0.),
                    ),
                    font_size_logical: super::MODAL_BUTTON_FONT_SIZE_LOGICAL * font_scale,
                    line_height_logical: 16. * font_scale,
                    color,
                    bold: false,
                },
                ChromeText::WRAP,
            ) {
                top += (item.buffer.layout_runs().count() as f32 * line) + 3. * s;
                self.modal_items.push(item);
            }
        }
        for (text, rect, color) in [
            ("Cancel", cancel, theme.text_primary),
            (
                dialog.confirm,
                confirm,
                if dialog.enabled {
                    theme.status_err
                } else {
                    theme.text_muted
                },
            ),
        ] {
            let icon_space = if text == dialog.confirm && rect.width >= 112. * s {
                20. * s
            } else {
                0.
            };
            let label_rect = Rect::new(
                rect.x + icon_space,
                rect.y,
                rect.width - icon_space,
                rect.height,
            );
            let label = ChromeLineSpec {
                text,
                left: label_rect.x,
                top: rect.y,
                max_w: label_rect.width - 4. * s,
                bounds: label_rect,
                font_size_logical: super::MODAL_BUTTON_FONT_SIZE_LOGICAL * font_scale,
                line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL * font_scale,
                color,
                bold: false,
            };
            if let Some(item) = self.build_chrome_text(label, ChromeText::CENTERED) {
                if icon_space > 0. {
                    let icon = Rect::new(item.left - icon_space, rect.y, 14. * s, rect.height);
                    self.modal_icon(dialog.confirm_icon, icon, 14. * s, color);
                }
                self.modal_items.push(item);
            }
        }
    }
}

struct Confirmation<'a> {
    title: &'a str,
    title_icon: WorkbenchIcon,
    lines: Vec<(String, theme::Rgba)>,
    confirm: &'a str,
    confirm_icon: WorkbenchIcon,
    enabled: bool,
}

fn submission_line(status: Option<(&str, bool)>, theme: &Theme) -> Option<(String, theme::Rgba)> {
    status.map(|(message, error)| {
        (
            message.to_owned(),
            if error {
                theme.status_err
            } else {
                theme.text_muted
            },
        )
    })
}
