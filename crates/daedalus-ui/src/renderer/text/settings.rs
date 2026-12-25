use super::{
    AppState, CHROME_FONT_SIZE_LOGICAL, CHROME_SUB_FONT_SIZE_LOGICAL, ChromeLineSpec, ChromeText,
    Rect, TextRenderer, Theme,
};
use crate::renderer::workbench_icons::WorkbenchIcon;
use crate::settings::{Control, SettingsDialog, SettingsLayout};

mod controls;

fn navigation_icon(control: Control) -> Option<WorkbenchIcon> {
    Some(match control {
        Control::WorkspacePage => WorkbenchIcon::Folder,
        Control::PreferencesPage => WorkbenchIcon::Settings,
        Control::AssignmentsPage => WorkbenchIcon::Launch,
        Control::WidgetsPage => WorkbenchIcon::Split,
        Control::CustomWidgetsPage | Control::CustomElements => WorkbenchIcon::Board,
        Control::SharingPage => WorkbenchIcon::Sharing,
        Control::TemplatesPage => WorkbenchIcon::Copy,
        Control::DiagnosticsPage | Control::StatusPage => WorkbenchIcon::Activity,
        Control::AgentDispatch => WorkbenchIcon::Board,
        Control::CustomEditorDefinition => WorkbenchIcon::Output,
        Control::CustomAppearance => WorkbenchIcon::Sun,
        Control::CustomAdvanced => WorkbenchIcon::Settings,
        _ => return None,
    })
}

/// What every part of the settings dialog reads while it is drawn.
#[derive(Clone, Copy)]
struct SettingsCx<'a> {
    state: &'a AppState,
    theme: &'a Theme,
    dialog: &'a SettingsDialog,
    layout: &'a SettingsLayout,
    scale: f32,
    glyph_width: f32,
    assignments: bool,
    assignment_caption_width: f32,
    status_caption_width: f32,
    preference_caption_width: f32,
    editor_page: Option<Control>,
    widget_editor: bool,
    compact_elements: bool,
    runner_output: bool,
    output: bool,
}

/// Icons and labels the control loop collects and draws after the rest of the dialog.
#[derive(Default)]
struct DeferredIcons {
    output_actions: Vec<(Control, Rect, WorkbenchIcon)>,
    navigation_icons: Vec<(WorkbenchIcon, Rect, crate::theme::Rgba)>,
    navigation_labels: Vec<(String, Rect, f32, crate::theme::Rgba)>,
    labeled_actions: Vec<(String, Rect, WorkbenchIcon, crate::theme::Rgba)>,
}

impl TextRenderer {
    pub(super) fn build_settings_items(&mut self, state: &AppState, theme: &Theme, w: f32, h: f32) {
        let dpi = self.scale_factor;
        let modal = state.settings.modal_rect(w, h, dpi);
        let dialog = &state.settings;
        let layout = dialog.layout(modal, dpi);
        let scale = layout.unit;
        let editor_page = dialog.widget_editor_page();
        let cx = SettingsCx {
            state,
            theme,
            dialog,
            layout: &layout,
            scale,
            glyph_width: self.cell_w * (CHROME_FONT_SIZE_LOGICAL * scale)
                / (self.font_size_logical * dpi),
            assignments: dialog.is_assignments_page(),
            assignment_caption_width: 136. * scale,
            status_caption_width: (124. * scale).min(layout.section.width * 0.44),
            preference_caption_width: (236. * scale).min(layout.section.width * 0.64),
            editor_page,
            widget_editor: editor_page.is_some(),
            compact_elements: editor_page == Some(Control::CustomElements)
                && layout.section.width / scale < 420.,
            runner_output: dialog.is_runner_output(),
            output: dialog.is_standalone_output(),
        };
        let section_icon = self.push_settings_header(&cx, modal);
        self.push_guidance(&cx);
        self.push_group_headings(&cx);
        let mut deferred = DeferredIcons::default();
        for &(c, r) in &layout.controls {
            self.render_control(&cx, &mut deferred, c, r);
        }
        self.push_settings_hint(&cx);
        self.push_report_readings(&cx);
        if let Some((icon, rect)) = section_icon {
            self.modal_icon(icon, rect, 14. * scale, theme.text_primary);
        }
        self.flush_deferred_icons(&cx, deferred);
    }

    fn settings_line_spec<'a>(
        &self,
        scale: f32,
        text: &'a str,
        rect: Rect,
        size: f32,
        color: crate::theme::Rgba,
    ) -> ChromeLineSpec<'a> {
        let dpi = self.scale_factor;
        let inset = 11.0 * scale;
        ChromeLineSpec {
            text,
            left: rect.x + inset,
            top: rect.y + (rect.height - size * 1.4 * scale) * 0.5,
            max_w: (rect.width - 2.0 * inset).max(1.0),
            bounds: rect,
            font_size_logical: size * scale / dpi,
            line_height_logical: size * 1.4 * scale / dpi,
            color,
            bold: false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn settings_line(
        &mut self,
        scale: f32,
        text: &str,
        rect: Rect,
        size: f32,
        color: crate::theme::Rgba,
        monospace: bool,
        centered: bool,
    ) {
        let spec = self.settings_line_spec(scale, text, rect, size, color);
        if monospace {
            if let Some(item) = self.build_chrome_text_in_family(
                spec,
                ChromeText::START,
                glyphon::Family::Monospace,
            ) {
                self.modal_items.push(item);
            }
        } else if centered {
            self.push_modal_button(spec);
        } else {
            self.push_modal_line(spec);
        }
    }

    /// Draws the dialog title, the section heading and the position label. Returns
    /// the section icon, which is drawn after the controls.
    fn push_settings_header(
        &mut self,
        cx: &SettingsCx<'_>,
        modal: Rect,
    ) -> Option<(WorkbenchIcon, Rect)> {
        let SettingsCx {
            theme,
            dialog,
            layout,
            scale,
            widget_editor,
            runner_output,
            output,
            ..
        } = *cx;
        let dpi = self.scale_factor;
        let icon = if runner_output {
            WorkbenchIcon::Warning
        } else if output {
            WorkbenchIcon::Output
        } else if dialog.is_terminal_launch() {
            WorkbenchIcon::Launch
        } else {
            WorkbenchIcon::Settings
        };
        let title_end = if (output && !runner_output) || dialog.has_header_close() {
            crate::layout::BUTTON_HEIGHT * dpi
        } else {
            0.
        };
        self.push_dialog_title(
            dialog.dialog_title(),
            icon,
            Rect {
                height: layout.title.height,
                ..modal
            },
            theme.text_primary,
            title_end,
        );
        let section = layout.section;
        let position = dialog.position_label();
        let count_width = if position.is_empty() {
            0.
        } else {
            let (width, fraction) = if dialog.is_assignments_page() {
                (120.0, 0.45)
            } else {
                (105.0, 0.30)
            };
            (width * scale).min(section.width * fraction)
        };
        let status_level = dialog.widget_output_level();
        let section_icon = if output {
            None
        } else if widget_editor {
            dialog.widget_editor_page().and_then(navigation_icon)
        } else if dialog.custom.sharing.active {
            Some(WorkbenchIcon::Sharing)
        } else {
            navigation_icon(dialog.page_control())
        };
        let section_left = if widget_editor {
            section.x - 11. * scale
        } else {
            section.x
        };
        let status_inset = if status_level.is_some() {
            13. * scale
        } else if section_icon.is_some() {
            21. * scale
        } else {
            0.
        };
        let title = dialog.heading();
        let mut heading = self.settings_line_spec(
            scale,
            &title,
            Rect {
                x: section_left + status_inset,
                width: section.right() - section_left - count_width - status_inset,
                ..section
            },
            if status_level.is_some() {
                13.
            } else {
                super::MODAL_TITLE_FONT_SIZE_LOGICAL
            },
            match status_level {
                Some(daedalus_proto::StatusLevel::Error) => theme.status_err,
                Some(_) => theme.text_muted,
                None => theme.text_primary,
            },
        );
        heading.bold = !output && status_level.is_none();
        self.push_modal_line(heading);
        if !position.is_empty() {
            self.settings_line(
                scale,
                &position,
                Rect {
                    x: section.right() - count_width,
                    width: count_width,
                    ..section
                },
                CHROME_SUB_FONT_SIZE_LOGICAL,
                theme.text_muted,
                false,
                true,
            );
        }
        section_icon.map(|icon| {
            let rect = Rect::new(
                section_left + 11. * scale,
                section.y,
                14. * scale,
                section.height,
            );
            (icon, rect)
        })
    }

    fn push_guidance(&mut self, cx: &SettingsCx<'_>) {
        let SettingsCx {
            state,
            theme,
            dialog,
            layout,
            scale,
            ..
        } = *cx;
        let line_height = layout.guidance.height * 0.5;
        let diagnostic_hint = dialog
            .is_diagnostics_page()
            .then(|| {
                state
                    .hover
                    .diagnostic_action
                    .or(Some(dialog.focus))
                    .filter(|control| {
                        matches!(
                            control,
                            Control::DiagnosticRefresh | Control::DiagnosticCopy
                        )
                    })
                    .map(|control| dialog.label(control))
            })
            .flatten();
        let report = dialog.widget_report();
        let report_status = report.map(|result| result.status_text());
        let report_freshness = report.map(|_| dialog.widget_report_freshness());
        let guidance = report_status.as_deref().map_or_else(
            || dialog.guidance(),
            |status| [status, report_freshness.as_deref().unwrap_or_default()],
        );
        for (index, message) in guidance.into_iter().enumerate() {
            self.settings_line(
                scale,
                if index == 0 {
                    diagnostic_hint.as_deref().unwrap_or(message)
                } else {
                    message
                },
                Rect {
                    y: layout.guidance.y + index as f32 * line_height,
                    height: line_height,
                    ..layout.guidance
                },
                CHROME_SUB_FONT_SIZE_LOGICAL,
                report.map_or(theme.text_muted, |result| {
                    crate::renderer::external_status_color(result.level, theme)
                }),
                false,
                false,
            );
        }
    }

    fn push_group_headings(&mut self, cx: &SettingsCx<'_>) {
        let SettingsCx {
            theme,
            layout,
            scale,
            ..
        } = *cx;
        for group in &layout.pane_widget_groups {
            if let Some(heading) = group.heading {
                self.settings_line(
                    scale,
                    group.group.label(),
                    heading,
                    CHROME_SUB_FONT_SIZE_LOGICAL,
                    theme.text_muted,
                    false,
                    false,
                );
            }
        }
        for group in &layout.widget_appearance_groups {
            self.settings_line(
                scale,
                group.group.label(),
                Rect {
                    x: group.heading.x - 8. * scale,
                    width: group.heading.width + 8. * scale,
                    ..group.heading
                },
                CHROME_SUB_FONT_SIZE_LOGICAL,
                theme.text_muted,
                false,
                false,
            );
        }
    }

    fn push_settings_hint(&mut self, cx: &SettingsCx<'_>) {
        let SettingsCx {
            state,
            theme,
            dialog,
            layout,
            scale,
            runner_output,
            ..
        } = *cx;
        let dpi = self.scale_factor;
        let refresh_feedback = dialog.widget_report_refresh_feedback();
        let inline_result = dialog.inline_widget_output();
        let inline_summary = inline_result.map(|result| result.status_text());
        let forwarding = runner_output
            .then(|| state.runner_report_recipient().err())
            .flatten();
        let hint = if let Some(prompt) = dialog.widget_exit_prompt() {
            prompt
        } else if dialog.is_standalone_output() {
            dialog
                .error
                .as_deref()
                .or(forwarding)
                .or(runner_output.then_some(crate::state::FAILURE_FORWARD_SCOPE))
                .unwrap_or_default()
        } else if dialog.status_feedback().is_some()
            || dialog.preset_launch_feedback().is_some()
            || dialog.widget_recovery_hint().is_some()
            || dialog.widget_save_feedback().is_some()
            || refresh_feedback.is_some()
        {
            dialog.hint()
        } else if dialog.error.is_none() && state.widget_action_in_view() {
            crate::state::WIDGET_ACTION_PROGRESS
        } else if dialog.error.is_none()
            && let Some(summary) = inline_summary.as_deref()
        {
            summary
        } else {
            dialog.hint()
        };
        let launch_summary = dialog.assignment_launch_summary();
        let show_launch_summary = launch_summary.is_some()
            && (hint.is_empty() || hint == "All text selected · Type to replace");
        if !hint.is_empty() && !show_launch_summary {
            let color = if dialog.widget_exit_prompt().is_some() {
                theme.text_muted
            } else if dialog.error.is_some()
                || dialog.widget_recovery_hint().is_some()
                || dialog
                    .status_feedback()
                    .or_else(|| dialog.preset_launch_feedback())
                    .or(refresh_feedback)
                    .is_some_and(|(_, failed)| failed)
            {
                theme.status_err
            } else if let Some(result) = inline_result
                .filter(|_| !state.widget_action_in_view() && refresh_feedback.is_none())
            {
                match result.level {
                    daedalus_proto::StatusLevel::Info => theme.text_muted,
                    level => crate::renderer::external_status_color(level, theme),
                }
            } else {
                theme.text_muted
            };
            if dialog.widget_exit_prompt().is_none()
                && dialog.error.is_some()
                && dialog.invalid_field.is_some_and(|field| {
                    field.is_text_editor() || matches!(field, Control::CustomAdvancedField(_))
                })
            {
                let rect = layout.hint;
                let inset = 11. * scale;
                self.push_modal_wrapped_text(
                    ChromeLineSpec {
                        text: hint,
                        left: rect.x + inset,
                        top: rect.y,
                        max_w: (rect.width - 2. * inset).max(1.),
                        bounds: rect,
                        font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL * scale / dpi,
                        line_height_logical: 14. * scale / dpi,
                        color,
                        bold: false,
                    },
                    glyphon::Family::SansSerif,
                    0,
                );
            } else {
                self.settings_line(
                    scale,
                    hint,
                    layout.hint,
                    CHROME_SUB_FONT_SIZE_LOGICAL,
                    color,
                    false,
                    false,
                );
            }
        }
        if show_launch_summary && let Some(summary) = launch_summary {
            let rect = layout.hint;
            let first = self.modal_items.len();
            self.push_modal_wrapped_text(
                ChromeLineSpec {
                    text: &summary,
                    left: rect.x + 8. * scale,
                    top: rect.y,
                    max_w: (rect.width - 16. * scale).max(1.),
                    bounds: rect,
                    font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL * scale / dpi,
                    line_height_logical: 14. * scale / dpi,
                    color: theme.text_muted,
                    bold: false,
                },
                glyphon::Family::SansSerif,
                0,
            );
            // Two lines fill the band. One line goes in the middle, clear of the rule above it.
            if let Some(item) = self.modal_items.get_mut(first) {
                let used = item.buffer.layout_runs().count() as f32 * 14. * scale;
                item.top += ((rect.height - used) * 0.5).max(0.);
            }
        }
    }

    fn push_report_readings(&mut self, cx: &SettingsCx<'_>) {
        let SettingsCx {
            theme,
            dialog,
            layout,
            scale,
            ..
        } = *cx;
        let dpi = self.scale_factor;
        for reading in &layout.report_readings {
            let control = reading.control;
            let rect = reading.bounds;
            let (caption, value) = dialog
                .widget_report_readings()
                .nth(match control {
                    Control::CustomDetail(index) => index,
                    _ => unreachable!("only report readings have a reading viewport"),
                })
                .unwrap_or_else(|| (None, std::borrow::Cow::Owned(dialog.label(control))));
            use crate::settings::{REPORT_FONT, REPORT_INSET, REPORT_LINE};
            let mut value_rect = rect;
            if reading.first_line == 0
                && let Some(caption) = caption
            {
                let caption_rect = Rect {
                    height: REPORT_LINE * scale,
                    ..rect
                };
                self.push_modal_line(ChromeLineSpec {
                    text: caption,
                    left: caption_rect.x + REPORT_INSET * scale,
                    top: caption_rect.y,
                    max_w: caption_rect.width - 2. * REPORT_INSET * scale,
                    bounds: caption_rect,
                    font_size_logical: REPORT_FONT * scale / dpi,
                    line_height_logical: REPORT_LINE * scale / dpi,
                    color: theme.text_muted,
                    bold: false,
                });
                value_rect.y += caption_rect.height;
                value_rect.height -= caption_rect.height;
            }
            let first_line = reading
                .first_line
                .saturating_sub(usize::from(caption.is_some()));
            if value_rect.height > 0. {
                self.push_modal_wrapped_text(
                    ChromeLineSpec {
                        text: &value,
                        left: value_rect.x + REPORT_INSET * scale,
                        top: value_rect.y,
                        max_w: value_rect.width - 2. * REPORT_INSET * scale,
                        bounds: value_rect,
                        font_size_logical: REPORT_FONT * scale / dpi,
                        line_height_logical: REPORT_LINE * scale / dpi,
                        color: theme.text_primary,
                        bold: false,
                    },
                    glyphon::Family::SansSerif,
                    first_line,
                );
            }
        }
    }

    /// Draws what the control loop deferred. The widget previews sit between the
    /// navigation icons and the action buttons, so that draw order is kept.
    fn flush_deferred_icons(&mut self, cx: &SettingsCx<'_>, deferred: DeferredIcons) {
        let SettingsCx {
            theme,
            dialog,
            layout,
            scale,
            runner_output,
            output,
            ..
        } = *cx;
        let dpi = self.scale_factor;
        let DeferredIcons {
            output_actions,
            navigation_icons,
            navigation_labels,
            labeled_actions,
        } = deferred;
        for (icon, rect, color) in navigation_icons {
            self.modal_icon(icon, rect, 14. * scale, color);
        }
        let navigation_end_padding = if layout.rail.is_some() { 7. } else { 5. } * scale;
        for (label, rect, inset, color) in navigation_labels {
            let line_height = 14. * scale;
            let spec = ChromeLineSpec {
                text: &label,
                left: rect.x + inset,
                top: rect.y,
                max_w: (rect.width - inset - navigation_end_padding).max(0.),
                bounds: rect,
                font_size_logical: super::MODAL_BUTTON_FONT_SIZE_LOGICAL * scale / dpi,
                line_height_logical: line_height / dpi,
                color,
                bold: false,
            };
            if let Some(mut item) = self.build_chrome_text(spec, ChromeText::WRAP) {
                let text_height = item.buffer.layout_runs().count() as f32 * line_height;
                item.top += (rect.height - text_height) * 0.5;
                self.modal_items.push(item);
            }
        }
        self.push_widget_previews(cx);
        for (label, rect, icon, color) in labeled_actions {
            self.modal_icon_button(&label, rect, icon, scale, color);
        }
        for (control, rect, icon) in output_actions {
            let header_close = control == Control::CloseSettings
                || (control == Control::Cancel && output && !runner_output);
            let color = if !dialog.enabled(control) {
                theme.text_muted
            } else if control.primary() {
                theme.border_focused
            } else if header_close && dialog.focus != control {
                theme.text_muted
            } else {
                theme.text_primary
            };
            if header_close {
                self.modal_icon(icon, rect, 14. * dpi, color);
            } else if control == Control::Cancel {
                self.modal_icon(icon, rect, 14. * scale, color);
            } else {
                self.modal_icon_button(&dialog.label(control), rect, icon, scale, color);
            }
        }
    }

    fn push_widget_previews(&mut self, cx: &SettingsCx<'_>) {
        let SettingsCx {
            theme,
            dialog,
            layout,
            scale,
            ..
        } = *cx;
        let appearance_sample = layout
            .preview
            .and_then(|preview| dialog.appearance_sample(preview, scale));
        if let Some(sample) = appearance_sample {
            let widget = crate::renderer::footer_widget::FooterWidget::appearance_sample(
                &sample.name,
                &sample.display,
                &sample.result,
            );
            let items = self.standalone_widget_text(Some(&widget), sample.bounds, theme, scale);
            self.modal_items.extend(items.into_iter().flatten());
        }
        if let Some(preview) = &layout.live_widget_preview {
            if preview.standalone.is_some()
                && let Some((name, definition, result)) = dialog.custom.tested_widget_sample()
            {
                let widget = crate::renderer::footer_widget::FooterWidget::from_definition(
                    name,
                    Some(definition),
                    Some(result),
                );
                let items =
                    self.standalone_widget_text(Some(&widget), preview.bounds, theme, scale);
                self.modal_items.extend(items.into_iter().flatten());
            }
            for row in &preview.rows {
                let items = self.widget_row_text(row, theme, scale, false);
                self.modal_items.extend(items);
            }
        }
    }

    fn push_modal_wrapped_text(
        &mut self,
        spec: ChromeLineSpec<'_>,
        family: glyphon::Family<'_>,
        first_line: usize,
    ) {
        use glyphon::cosmic_text::{Ellipsize, Scroll};
        if let Some(item) =
            self.build_chrome_text_with(spec, ChromeText::WRAP, family, |buffer, attrs, shaping| {
                buffer.set_text(spec.text, attrs, shaping, None);
                buffer.set_ellipsize(Ellipsize::None);
                let height = buffer.metrics().line_height;
                buffer.set_scroll(Scroll::new(0, first_line as f32 * height, 0.));
            })
        {
            self.modal_items.push(item);
        }
    }

    pub(super) fn modal_icon_button(
        &mut self,
        label: &str,
        rect: Rect,
        icon: WorkbenchIcon,
        unit: f32,
        color: crate::theme::Rgba,
    ) {
        let font = super::MODAL_BUTTON_FONT_SIZE_LOGICAL;
        let ratio = unit / self.scale_factor;
        let spec = ChromeLineSpec {
            text: label,
            left: rect.x + 5. * unit,
            top: rect.y + (rect.height - font * 1.4 * unit) * 0.5,
            max_w: (rect.width - 10. * unit).max(1.),
            bounds: rect,
            font_size_logical: font * ratio,
            line_height_logical: font * 1.4 * ratio,
            color,
            bold: false,
        };
        let Some(mut item) = self.build_chrome_text(spec, ChromeText::CENTERED) else {
            return;
        };
        let label_width = item
            .buffer
            .layout_runs()
            .next()
            .map_or(0., |run| run.line_w);
        let icon_span = 21. * unit;
        if label_width > 0. && label_width + icon_span <= spec.max_w {
            item.left += icon_span * 0.5;
            let icon_rect = Rect::new(item.left - icon_span, rect.y, 14. * unit, rect.height);
            self.modal_icon(icon, icon_rect, 14. * unit, color);
        } else if 14. * unit <= rect.width && 14. * unit <= rect.height {
            self.modal_icon(icon, rect, 14. * unit, color);
            return;
        }
        self.modal_items.push(item);
    }
}
