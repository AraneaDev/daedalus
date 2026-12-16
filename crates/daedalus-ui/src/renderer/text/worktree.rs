use super::{
    AppState, CHROME_FONT_SIZE_LOGICAL, CHROME_LINE_HEIGHT_LOGICAL, ChromeLineSpec, Rect,
    TextRenderer, Theme, truncate_left_with_ellipsis,
};
use crate::layout::overlays::{
    WorktreeListLayout, worktree_branch_intents, worktree_button_rects, worktree_content_scale,
    worktree_header, worktree_input_rect, worktree_submission_status, worktree_target_rects,
};
use crate::renderer::workbench_icons::WorkbenchIcon;
use crate::state::{ConnectionState, WorktreeControl, WorktreeModalState};
use daedalus_proto::actions_v2::BranchIntent;

impl TextRenderer {
    pub(super) fn build_worktree_modal_items(
        &mut self,
        state: &AppState,
        theme: &Theme,
        screen_w: f32,
        screen_h: f32,
    ) {
        let dpi = self.scale_factor;
        let worktree = &state.worktree_modal;
        let count = worktree.worktrees.len();
        let (modal, list) =
            WorktreeListLayout::for_view(screen_w, screen_h, dpi, count, worktree.checkout_scroll);
        let s = worktree_content_scale(modal, dpi);
        let font_scale = s / dpi;
        let input_rect = worktree_input_rect(modal, dpi);

        self.push_dialog_title(
            "New Git Worktree",
            WorkbenchIcon::Branch,
            worktree_header(modal, dpi),
            theme.text_primary,
            0.,
        );

        self.push_modal_line(ChromeLineSpec {
            text: "Branch",
            left: input_rect.x,
            top: input_rect.y - 22.0 * s,
            max_w: input_rect.width,
            bounds: modal,
            font_size_logical: super::CHROME_SUB_FONT_SIZE_LOGICAL * font_scale,
            line_height_logical: super::MODAL_TITLE_FONT_SIZE_LOGICAL * font_scale,
            color: theme.text_muted,
            bold: false,
        });

        let text_top = input_rect.y + (input_rect.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5;
        if worktree.branch_input.is_empty() || worktree.missing_branch() {
            if worktree.focus == WorktreeControl::Branch {
                self.push_modal_line(ChromeLineSpec {
                    text: "|",
                    left: input_rect.x + 10.0 * s,
                    top: text_top,
                    max_w: 12.0 * s,
                    bounds: input_rect,
                    font_size_logical: CHROME_FONT_SIZE_LOGICAL * font_scale,
                    line_height_logical: CHROME_LINE_HEIGHT_LOGICAL * font_scale,
                    color: theme.border_focused,
                    bold: true,
                });
            }
            self.push_modal_line(ChromeLineSpec {
                text: if worktree.missing_branch() {
                    "Enter a branch name"
                } else {
                    "feat/..."
                },
                left: input_rect.x + 20.0 * s,
                top: text_top,
                max_w: (input_rect.width - 28.0 * s).max(1.0),
                bounds: input_rect,
                font_size_logical: CHROME_FONT_SIZE_LOGICAL * font_scale,
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL * font_scale,
                color: if worktree.missing_branch() {
                    theme.status_err
                } else {
                    theme.text_muted
                },
                bold: false,
            });
        } else {
            let usable_w = (input_rect.width - 24.0 * s).max(16.0);
            let approx_char_w = (CHROME_FONT_SIZE_LOGICAL * s * 0.62).max(1.0);
            let max_chars = ((usable_w / approx_char_w).floor() as usize)
                .saturating_sub(1)
                .max(4);
            let truncated = truncate_left_with_ellipsis(&worktree.branch_input, max_chars);
            let typed = if worktree.focus == WorktreeControl::Branch {
                format!("{truncated}|")
            } else {
                truncated
            };
            self.push_modal_line(ChromeLineSpec {
                text: &typed,
                left: input_rect.x + 10.0 * s,
                top: text_top,
                max_w: (input_rect.width - 20.0 * s).max(1.0),
                bounds: input_rect,
                font_size_logical: CHROME_FONT_SIZE_LOGICAL * font_scale,
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL * font_scale,
                color: theme.text_primary,
                bold: false,
            });
        }

        let options = worktree_branch_intents(modal, dpi);
        let label_line = |text, x, y, width, color| ChromeLineSpec {
            text,
            left: x,
            top: y,
            max_w: width,
            bounds: modal,
            font_size_logical: 13. * font_scale,
            line_height_logical: 17. * font_scale,
            color,
            bold: false,
        };
        self.push_modal_line(label_line(
            "Branch intent",
            options[0].x + 5. * s,
            options[0].y - 18. * s,
            input_rect.width,
            theme.text_muted,
        ));
        for (rect, intent) in options.into_iter().zip(WorktreeModalState::BRANCH_INTENTS) {
            let label = if rect.width < 160. * s {
                match intent {
                    BranchIntent::Create => "New branch",
                    BranchIntent::Existing => "Existing branch",
                }
            } else {
                WorktreeModalState::branch_intent_label(intent)
            };
            self.push_modal_line(label_line(
                label,
                rect.x + 25. * s,
                rect.y + (rect.height - 17. * s) / 2.,
                (rect.width - 25. * s).max(0.),
                theme.text_primary,
            ));
        }

        let fields = worktree_target_rects(modal, dpi);
        if state.daemon_features.worktree_target {
            for ((control, label, value, placeholder), rect) in
                worktree.target_fields().into_iter().zip(fields)
            {
                self.push_modal_line(label_line(
                    label,
                    rect.x,
                    rect.y - 20. * s,
                    rect.width,
                    theme.text_muted,
                ));
                let width = (rect.width - 18. * s).max(0.);
                let max_chars = (width / (8. * s).max(1.)) as usize;
                let focused = worktree.focus == control;
                let text = if value.is_empty() {
                    format!("{}{placeholder}", if focused { "| " } else { "" })
                } else {
                    let mut text =
                        truncate_left_with_ellipsis(value, max_chars.saturating_sub(1).max(1));
                    if focused {
                        text.push('|');
                    }
                    text
                };
                self.push_modal_line(ChromeLineSpec {
                    text: &text,
                    left: rect.x + 9. * s,
                    top: rect.y + (rect.height - 17. * s) / 2.,
                    max_w: width,
                    bounds: rect,
                    font_size_logical: 13. * font_scale,
                    line_height_logical: 17. * font_scale,
                    color: if value.is_empty() {
                        theme.text_muted
                    } else {
                        theme.text_primary
                    },
                    bold: false,
                });
            }
        } else {
            self.push_modal_line(label_line(
                "Base and exact path are unavailable on this connection.",
                input_rect.x,
                fields[0].y,
                input_rect.width,
                theme.text_muted,
            ));
        }

        let panel = list.panel;
        if state.daemon_features.worktree_discovery {
            self.push_modal_line(label_line(
                "Open existing checkout",
                panel.x + 8. * s,
                panel.y + 4. * s,
                (panel.width - 16. * s).max(0.),
                theme.text_primary,
            ));
        }
        if let Some(context) = worktree.repository_context() {
            self.push_modal_line(ChromeLineSpec {
                text: &context,
                left: panel.x + 8. * s,
                top: panel.y
                    + if state.daemon_features.worktree_discovery {
                        20. * s
                    } else {
                        4. * s
                    },
                max_w: (panel.width - 16. * s).max(0.),
                bounds: panel,
                font_size_logical: 12. * font_scale,
                line_height_logical: 15. * font_scale,
                color: theme.text_muted,
                bold: false,
            });
        }
        if state.daemon_features.worktree_discovery {
            if list.visible.is_empty() {
                let row = list.row(0);
                if worktree.discovery_error.is_some() {
                    self.modal_icon_button(
                        worktree.worktree_status(),
                        row,
                        WorkbenchIcon::Refresh,
                        s,
                        theme.text_primary,
                    );
                } else {
                    self.push_modal_line(label_line(
                        worktree.worktree_status(),
                        row.x + 8. * s,
                        row.y + (row.height - 17. * s) / 2.,
                        (row.width - 16. * s).max(0.),
                        theme.text_muted,
                    ));
                }
            }
            for index in list.visible.clone() {
                let checkout = &worktree.worktrees[index];
                let row = list.row(index);
                let label = WorktreeModalState::checkout_label(checkout);
                let color =
                    if state.connection == ConnectionState::Connected && !worktree.submitting {
                        theme.text_primary
                    } else {
                        theme.text_muted
                    };
                self.modal_icon(
                    WorkbenchIcon::ChevronRight,
                    Rect::new(row.x + 4. * s, row.y, 14. * s, row.height),
                    12. * s,
                    color,
                );
                let width = (row.width - 30. * s).max(0.);
                let label = super::truncate_right_with_ellipsis(
                    &label,
                    (width / (7. * s).max(1.)) as usize,
                );
                self.push_modal_line(ChromeLineSpec {
                    text: &label,
                    left: row.x + 22. * s,
                    top: row.y + (row.height - 17. * s) / 2.,
                    max_w: width,
                    bounds: row,
                    font_size_logical: 13. * font_scale,
                    line_height_logical: 17. * font_scale,
                    color,
                    bold: false,
                });
            }
        }

        if let Some((message, error)) = worktree.submission_status() {
            let status = worktree_submission_status(modal, dpi);
            let commit_label = worktree.commit().map(|commit| format!("Commit · {commit}"));
            if let Some(text) = commit_label.as_deref() {
                self.push_modal_line(label_line(
                    text,
                    status.x,
                    status.y - 18. * s,
                    status.width,
                    theme.text_primary,
                ));
            }
            let limit = (status.width / (7. * s).max(1.)) as usize;
            let text = if !error && worktree.review().is_some() {
                truncate_left_with_ellipsis(message, limit)
            } else {
                super::truncate_right_with_ellipsis(message, limit)
            };
            self.push_modal_line(label_line(
                &text,
                status.x,
                status.y,
                status.width,
                if error {
                    theme.status_err
                } else {
                    theme.text_muted
                },
            ));
        }

        let (cancel, create) = worktree_button_rects(modal, dpi);
        let enabled = state.can_create_worktree();
        let connected = state.connection == ConnectionState::Connected;
        for (rect, label, color) in [
            (cancel, "Cancel", theme.text_primary),
            (
                create,
                if !connected {
                    "Waiting for daemon"
                } else if create.width >= 110.0 * s {
                    "Create worktree"
                } else {
                    "Create"
                },
                if enabled {
                    theme.border_focused
                } else {
                    theme.text_muted
                },
            ),
        ] {
            if rect == cancel {
                self.modal_icon_button(label, rect, WorkbenchIcon::Close, s, color);
                continue;
            }
            if connected {
                self.modal_icon_button(label, rect, WorkbenchIcon::Branch, s, color);
                continue;
            }
            self.push_modal_button(ChromeLineSpec {
                text: label,
                left: rect.x + 8.0 * s,
                top: rect.y + (rect.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
                max_w: (rect.width - 16.0 * s).max(1.0),
                bounds: rect,
                font_size_logical: super::MODAL_BUTTON_FONT_SIZE_LOGICAL * font_scale,
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL * font_scale,
                color,
                bold: false,
            });
        }
    }
}
