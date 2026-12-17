//! Per-control renderers for the settings dialog. `render_control` picks the
//! first branch that matches a control, in the same order the dialog always used.

use super::super::{
    CHROME_FONT_SIZE_LOGICAL, CHROME_SUB_FONT_SIZE_LOGICAL, ChromeLineSpec,
    MODAL_BUTTON_FONT_SIZE_LOGICAL, Rect, TextRenderer, label_with_trailing_detail,
};
use super::{DeferredIcons, SettingsCx, navigation_icon};
use crate::layout::overlays::modal_choice_box;
use crate::renderer::workbench_icons::WorkbenchIcon;
use crate::settings::{Control, OUTPUT_INSET, OUTPUT_ROW, output_columns};

fn field_caption_rect(cx: &SettingsCx<'_>, c: Control) -> Option<Rect> {
    cx.layout
        .field_captions
        .iter()
        .find_map(|&(control, rect)| (c == control).then_some(rect))
}

fn pane_widget_caption_width_of(scale: f32, r: Rect) -> f32 {
    (120. * scale).min(r.width * 0.60)
}

fn field_caption_width(cx: &SettingsCx<'_>, c: Control, r: Rect, caption: &str) -> f32 {
    let SettingsCx {
        dialog,
        scale,
        assignments,
        assignment_caption_width,
        status_caption_width,
        preference_caption_width,
        editor_page,
        widget_editor,
        ..
    } = *cx;
    let stacked_caption = field_caption_rect(cx, c);
    let pane_widget_caption_width = pane_widget_caption_width_of(scale, r);
    if stacked_caption.is_some() {
        0.
    } else if assignments {
        assignment_caption_width
    } else if dialog.is_workspace_page() {
        (182. * scale).min(r.width * 0.53)
    } else if dialog.is_preferences_page() {
        preference_caption_width
    } else if dialog.is_pane_widgets_page() {
        pane_widget_caption_width
    } else if dialog.is_status_page() {
        status_caption_width
    } else if dialog.is_custom_page() || widget_editor {
        // Line up the editor's values even when neighboring captions differ in length.
        // The standalone import path carries a longer description.
        let width = match c {
            crate::settings::Control::CustomRoot => caption.chars().count() as f32 * 8.0 + 24.0,
            Control::CustomAdvancedField(crate::settings::AdvancedField::PrimaryAction) => 136.,
            Control::CustomAdvancedField(_) => 84.,
            _ => 160.0,
        };
        let fraction = if editor_page == Some(Control::CustomEditorDefinition) {
            0.56
        } else {
            0.68
        };
        (width * scale).min(r.width * fraction)
    } else {
        (100.0 * scale).min(r.width * 0.38)
    }
}

fn action_label(cx: &SettingsCx<'_>, c: Control, r: Rect) -> String {
    let SettingsCx {
        dialog,
        scale,
        widget_editor,
        ..
    } = *cx;
    let compact_template_action = r.width <= 190. * scale;
    let mut label = match c {
        Control::ReviewLibraryTemplate if compact_template_action => "Review file".into(),
        Control::ExportLibraryTemplate if compact_template_action => "Export TOML".into(),
        Control::RemoveLibraryTemplate if compact_template_action => "Remove".into(),
        Control::Launch if r.width < 150. * scale && dialog.is_assignments_page() => {
            dialog.assignment_launch_button(true)
        }
        _ => dialog.label(c),
    };
    if widget_editor && r.width < 150. * scale {
        use crate::settings::Control::*;
        label = match c {
            CustomBack if r.width < 140. * scale => "Back".into(),
            CustomPreview if r.width < 115. * scale => "Preview".into(),
            CustomSave if r.width < 105. * scale => "Save".into(),
            CustomDiscardDefinition if r.width < 115. * scale => "Discard".into(),
            CustomDiscardDefinition => "Discard JSON".into(),
            CustomApplyDefinition if r.width < 115. * scale => "Apply".into(),
            CustomApplyDefinition => "Apply draft".into(),
            _ => label,
        };
    }
    if matches!(
        c,
        crate::settings::Control::ServiceWidget | crate::settings::Control::RunnerWidget
    ) && r.width < 170. * scale
        && label.starts_with("Remove ")
    {
        // The controls above identify the role on narrow layouts.
        // AccessKit still exposes the full label.
        label = "Remove".into();
    }
    label
}

impl TextRenderer {
    pub(super) fn render_control(
        &mut self,
        cx: &SettingsCx<'_>,
        deferred: &mut DeferredIcons,
        c: Control,
        r: Rect,
    ) {
        let SettingsCx {
            dialog,
            layout,
            output,
            ..
        } = *cx;
        if c == Control::CustomDetail(0) && layout.live_widget_preview.is_some() {
            return;
        }
        if c == Control::CloseSettings {
            deferred.output_actions.push((c, r, WorkbenchIcon::Close));
            return;
        }
        if let Some(title) = c.settings_scope_heading() {
            let mut heading = self.settings_line_spec(
                cx.scale,
                title,
                r,
                CHROME_SUB_FONT_SIZE_LOGICAL,
                cx.theme.text_muted,
            );
            heading.bold = true;
            self.push_modal_line(heading);
            return;
        }
        if let Some(checked) = dialog.checkbox_checked(c) {
            self.render_checkbox(cx, c, r, checked);
            return;
        }
        if c == Control::RunnerRecipient {
            self.render_runner_recipient(cx, r);
            return;
        }
        if output {
            let icon = match c {
                Control::Cancel => Some(WorkbenchIcon::Close),
                Control::ForwardOutput => Some(WorkbenchIcon::Forward),
                Control::SharingChooseImport => Some(WorkbenchIcon::Folder),
                Control::SharingChooseExport => Some(WorkbenchIcon::Save),
                Control::RerunOutput => Some(WorkbenchIcon::Refresh),
                _ => None,
            };
            if let Some(icon) = icon {
                deferred.output_actions.push((c, r, icon));
                return;
            }
        }
        if dialog.is_widget_report_text(c) {
            return;
        }
        if self.render_output_row(cx, c, r) {
            return;
        }
        if self.render_section_heading(cx, deferred, c, r) {
            return;
        }
        let selected = dialog.page_selected(c);
        if let Some(icon) = navigation_icon(c) {
            self.render_nav_entry(cx, deferred, c, r, icon, selected);
            return;
        }
        if let Some(caption) = c.field_label() {
            self.render_field(cx, c, r, caption);
            return;
        }
        self.render_action_button(cx, deferred, c, r, selected);
    }

    fn render_checkbox(&mut self, cx: &SettingsCx<'_>, c: Control, r: Rect, checked: bool) {
        let SettingsCx {
            theme,
            dialog,
            scale,
            ..
        } = *cx;
        let square = modal_choice_box(r, scale);
        let square = if c == Control::CustomPin {
            Rect {
                x: square.x + 9. * scale,
                ..square
            }
        } else {
            square
        };
        if checked {
            self.settings_line(
                scale,
                "✓",
                Rect::new(
                    square.x - 11. * scale,
                    square.y,
                    square.width + 22. * scale,
                    square.height,
                ),
                12.,
                theme.bg_pane,
                false,
                true,
            );
        }
        let inset = square.x - r.x + square.width - 3. * scale;
        let color = if dialog.enabled(c) {
            theme.text_primary
        } else {
            theme.text_muted
        };
        self.settings_line(
            scale,
            &dialog.label(c),
            Rect::new(r.x + inset, r.y, r.width - inset, r.height),
            CHROME_FONT_SIZE_LOGICAL,
            color,
            false,
            false,
        );
    }

    fn render_runner_recipient(&mut self, cx: &SettingsCx<'_>, r: Rect) {
        let SettingsCx {
            state,
            theme,
            scale,
            ..
        } = *cx;
        let caption_width = 110. * scale;
        let glyph_width = 14. * scale;
        let end_padding = 10. * scale;
        self.settings_line(
            scale,
            "Send to agent",
            Rect {
                width: caption_width,
                ..r
            },
            CHROME_SUB_FONT_SIZE_LOGICAL,
            theme.text_muted,
            false,
            false,
        );
        self.settings_line(
            scale,
            &state.runner_report_recipient_name(),
            Rect::new(
                r.x + caption_width,
                r.y,
                (r.width - caption_width - glyph_width - end_padding).max(0.),
                r.height,
            ),
            CHROME_SUB_FONT_SIZE_LOGICAL,
            theme.text_primary,
            false,
            false,
        );
        self.modal_icon(
            WorkbenchIcon::ChevronDown,
            Rect::new(
                r.right() - end_padding - glyph_width,
                r.y,
                glyph_width,
                r.height,
            ),
            glyph_width,
            theme.text_muted,
        );
    }

    /// Draws a widget output row. Returns false when `c` is not one.
    fn render_output_row(&mut self, cx: &SettingsCx<'_>, c: Control, r: Rect) -> bool {
        let SettingsCx {
            theme,
            dialog,
            layout,
            scale,
            ..
        } = *cx;
        let dpi = self.scale_factor;
        if let Control::CustomDetail(index) = c
            && let Some(row) = dialog.output_row(index)
            && let Some(reading) = layout
                .output_readings
                .iter()
                .find(|reading| reading.control == c)
        {
            let mut x = r.x;
            for column in output_columns(row, r.width, scale) {
                let rect = Rect {
                    x,
                    width: column.width,
                    ..r
                };
                x += column.width;
                if reading.first_line > 0 && reading.first_line >= column.line_count(scale) {
                    continue;
                }
                self.push_modal_wrapped_text(
                    ChromeLineSpec {
                        text: column.text,
                        left: rect.x + OUTPUT_INSET * scale,
                        top: rect.y,
                        max_w: column.text_width(scale),
                        bounds: rect,
                        font_size_logical: column.font_size * scale / dpi,
                        line_height_logical: OUTPUT_ROW * scale / dpi,
                        color: if column.muted {
                            theme.text_muted
                        } else {
                            theme.text_primary
                        },
                        bold: false,
                    },
                    column.family,
                    reading.first_line,
                );
            }
            return true;
        }
        false
    }

    /// Draws a diagnostics or status section heading. Returns false when `c` is not one.
    fn render_section_heading(
        &mut self,
        cx: &SettingsCx<'_>,
        deferred: &mut DeferredIcons,
        c: Control,
        r: Rect,
    ) -> bool {
        let SettingsCx {
            theme,
            dialog,
            scale,
            ..
        } = *cx;
        let heading = dialog
            .diagnostic_section(c)
            .map(|section| {
                use crate::settings::DiagnosticSection::*;
                let icon = match section {
                    Workspace => WorkbenchIcon::Folder,
                    DaemonSession => WorkbenchIcon::Activity,
                    RecentActivity | CachedActivity => WorkbenchIcon::History,
                };
                (section.title(), icon)
            })
            .or_else(|| {
                let icon = match c {
                    Control::StatusExternalHeading => WorkbenchIcon::Activity,
                    Control::StatusAgentHeading => WorkbenchIcon::TerminalActions,
                    Control::StatusSourcesHeading => WorkbenchIcon::History,
                    _ => return None,
                };
                Some((c.status_heading()?, icon))
            });
        if let Some((title, icon)) = heading {
            let indent = 21. * scale;
            deferred.navigation_icons.push((
                icon,
                Rect::new(r.x + 11. * scale, r.y, 14. * scale, r.height),
                theme.text_muted,
            ));
            self.settings_line(
                scale,
                title,
                Rect::new(r.x + indent, r.y, r.width - indent, r.height),
                CHROME_FONT_SIZE_LOGICAL,
                theme.text_primary,
                false,
                false,
            );
            return true;
        }
        false
    }

    fn render_nav_entry(
        &mut self,
        cx: &SettingsCx<'_>,
        deferred: &mut DeferredIcons,
        c: Control,
        r: Rect,
        icon: WorkbenchIcon,
        selected: bool,
    ) {
        let SettingsCx {
            theme,
            dialog,
            layout,
            scale,
            ..
        } = *cx;
        let inset = if layout.rail.is_some() { 9. } else { 5. } * scale;
        let color = if !dialog.enabled(c) {
            theme.text_muted
        } else if selected {
            theme.border_focused
        } else {
            theme.text_primary
        };
        deferred.navigation_icons.push((
            icon,
            Rect::new(r.x + inset, r.y, 14. * scale, r.height),
            color,
        ));
        deferred
            .navigation_labels
            .push((dialog.label(c), r, inset + 21. * scale, color));
    }

    fn render_field(&mut self, cx: &SettingsCx<'_>, c: Control, r: Rect, caption: String) {
        let SettingsCx {
            theme,
            dialog,
            scale,
            glyph_width,
            ..
        } = *cx;
        let stacked_caption = field_caption_rect(cx, c);
        if c.is_text_editor() {
            self.render_text_editor(cx, c, r, &caption);
            return;
        }
        let caption_width = field_caption_width(cx, c, r, &caption);
        let value = Rect::new(r.x + caption_width, r.y, r.width - caption_width, r.height);
        let columns = ((value.width - 22.0 * scale) / glyph_width).max(1.0) as usize;
        if matches!(c, Control::Argument(_)) {
            self.settings_line(
                scale,
                &caption,
                stacked_caption.unwrap_or(Rect::new(
                    r.x,
                    r.y,
                    caption_width,
                    crate::settings::ARGUMENT_FIELD_HEIGHT * scale,
                )),
                CHROME_SUB_FONT_SIZE_LOGICAL,
                theme.text_muted,
                false,
                false,
            );
            for (index, text) in dialog
                .multiline_display_lines(c, columns, r.height / scale)
                .into_iter()
                .enumerate()
            {
                self.settings_line(
                    scale,
                    &text,
                    Rect::new(
                        value.x,
                        r.y + index as f32 * crate::settings::ARGUMENT_LINE_HEIGHT * scale,
                        value.width,
                        crate::settings::ARGUMENT_FIELD_HEIGHT * scale,
                    ),
                    CHROME_FONT_SIZE_LOGICAL,
                    theme.text_primary,
                    false,
                    false,
                );
            }
            return;
        }
        let display = dialog.visible_label(c, columns + caption.len() + 3);
        let value_text = display
            .strip_prefix(&format!("{caption}   "))
            .unwrap_or(&display);
        let placeholder = c.field_placeholder();
        let code = placeholder.is_some() || c == Control::CustomArguments;
        let visible_caption = match c {
            Control::PreferenceFont => "Terminal font size (px)",
            Control::CustomPaneWidgetPreset(_) => "Custom preset",
            Control::ServiceLabel | Control::RunnerLabel => "Label",
            _ => &caption,
        };
        self.settings_line(
            scale,
            visible_caption,
            stacked_caption.unwrap_or(Rect::new(r.x, r.y, caption_width, r.height)),
            CHROME_SUB_FONT_SIZE_LOGICAL,
            theme.text_muted,
            false,
            false,
        );
        self.settings_line(
            scale,
            value_text,
            value,
            CHROME_FONT_SIZE_LOGICAL,
            theme.text_primary,
            code,
            false,
        );
        if let Some(text) = placeholder
            && dialog.value(c) == Some("")
        {
            let inset = if value_text.is_empty() {
                0.
            } else {
                6. * scale
            };
            self.settings_line(
                scale,
                text,
                Rect::new(
                    value.x + inset,
                    value.y,
                    (value.width - inset).max(0.),
                    value.height,
                ),
                CHROME_SUB_FONT_SIZE_LOGICAL,
                theme.text_muted,
                true,
                false,
            );
        }
    }

    fn render_text_editor(&mut self, cx: &SettingsCx<'_>, c: Control, r: Rect, caption: &str) {
        let SettingsCx {
            theme,
            dialog,
            scale,
            glyph_width,
            ..
        } = *cx;
        let caption_height = crate::settings::DEFINITION_CAPTION_HEIGHT * scale;
        self.settings_line(
            scale,
            caption,
            Rect::new(r.x, r.y, r.width, caption_height),
            CHROME_SUB_FONT_SIZE_LOGICAL,
            theme.text_muted,
            false,
            false,
        );
        let columns = ((r.width - 22. * scale) / glyph_width).max(1.) as usize;
        for (index, text) in dialog
            .multiline_display_lines(c, columns, r.height / scale)
            .into_iter()
            .enumerate()
        {
            self.settings_line(
                scale,
                &text,
                Rect::new(
                    r.x,
                    r.y + caption_height
                        + index as f32 * crate::settings::ARGUMENT_LINE_HEIGHT * scale,
                    r.width,
                    crate::settings::ARGUMENT_FIELD_HEIGHT * scale,
                ),
                CHROME_FONT_SIZE_LOGICAL,
                theme.text_primary,
                true,
                false,
            );
        }
    }

    fn render_action_button(
        &mut self,
        cx: &SettingsCx<'_>,
        deferred: &mut DeferredIcons,
        c: Control,
        r: Rect,
        selected: bool,
    ) {
        let SettingsCx {
            state,
            theme,
            dialog,
            scale,
            glyph_width,
            ..
        } = *cx;
        let mut label = action_label(cx, c, r);
        let read_only = dialog.is_read_only_text(c);
        let enabled = dialog.enabled(c) && !state.settings_widget_action_pending(c);
        let color = if c.element_base() == Control::CustomElementPosition {
            theme.text_muted
        } else if read_only {
            theme.text_primary
        } else if !enabled {
            theme.text_muted
        } else if c == Control::CustomDiscardDraft {
            theme.status_err
        } else if c.primary() || selected {
            theme.border_focused
        } else {
            theme.text_primary
        };
        if matches!(c, Control::ChooseStatusAgent(_))
            && let Some((name, suffix)) = label.rsplit_once(" · ")
        {
            // Keep the pane ID visible even when the Agent name is shortened.
            let columns = ((r.width - 44. * scale) / glyph_width).floor().max(1.) as usize;
            label = label_with_trailing_detail(name, suffix, columns);
        }
        let picker = dialog.picker_expanded(c).filter(|_| c.picker() == Some(c));
        if let Some(expanded) = picker {
            let icon = if expanded {
                WorkbenchIcon::ChevronUp
            } else {
                WorkbenchIcon::ChevronDown
            };
            deferred.navigation_icons.push((
                icon,
                Rect::new(r.right() - 24. * scale, r.y, 14. * scale, r.height),
                theme.text_muted,
            ));
        }
        let arrow_space = if c == Control::CustomTemplate {
            // The shared text inset supplies the rest of the space before the chevron.
            13. * scale
        } else if picker.is_some() {
            22. * scale
        } else {
            0.
        };
        if self.render_captioned_value(cx, c, r, &label, color, arrow_space) {
            return;
        }
        if picker.is_some() {
            self.settings_line(
                scale,
                &label,
                Rect {
                    width: r.width - arrow_space,
                    ..r
                },
                MODAL_BUTTON_FONT_SIZE_LOGICAL,
                color,
                false,
                false,
            );
            return;
        }
        if self.render_list_option(cx, deferred, c, r, &label, color) {
            return;
        }
        self.render_icon_action(cx, deferred, c, r, label, color);
    }

    /// Draws a caption and its value in aligned columns. Returns false when the
    /// control does not use that layout.
    fn render_captioned_value(
        &mut self,
        cx: &SettingsCx<'_>,
        c: Control,
        r: Rect,
        label: &str,
        color: crate::theme::Rgba,
        arrow_space: f32,
    ) -> bool {
        let SettingsCx {
            theme,
            scale,
            glyph_width,
            assignments,
            assignment_caption_width,
            status_caption_width,
            preference_caption_width,
            ..
        } = *cx;
        let stacked_caption = field_caption_rect(cx, c);
        let pane_widget_caption_width = pane_widget_caption_width_of(scale, r);
        let pane_caption = match c {
            Control::PaneWidgetVisibility(_) => Some("Enabled"),
            Control::ServicePreset | Control::RunnerPreset => Some("Preset"),
            Control::RunnerDuration => Some("Show duration"),
            Control::RunnerWarnings => Some("Show warnings"),
            _ => None,
        };
        let aligned_assignment =
            assignments && matches!(c, Control::Role | Control::ExecutablePreset);
        let aligned_status = matches!(
            c,
            Control::StatusLevelChoice | Control::StatusAgentPane | Control::AgentStateChoice
        );
        let aligned_preferences = matches!(c, Control::PreferenceTheme | Control::PreferenceAgent);
        let aligned_widget = matches!(
            c.element_base(),
            Control::CustomTemplate
                | Control::CustomOutput
                | Control::CustomPrimaryAction
                | Control::CustomElementTarget
                | Control::CustomElementType
                | Control::CustomElementAction
        );
        if (pane_caption.is_some()
            || aligned_assignment
            || aligned_status
            || aligned_preferences
            || aligned_widget)
            && let Some((caption, value)) = label.split_once(" · ")
        {
            let caption_width = if stacked_caption.is_some() {
                0.
            } else if aligned_assignment {
                assignment_caption_width
            } else if aligned_status {
                status_caption_width
            } else if aligned_preferences {
                preference_caption_width
            } else if c == Control::CustomTemplate {
                (60. * scale).min(r.width * 0.48)
            } else if c == Control::CustomElementTarget {
                (116. * scale).min(r.width * 0.56)
            } else if aligned_widget {
                (160. * scale).min(r.width * 0.48)
            } else {
                pane_widget_caption_width
            };
            let value_width = r.width - caption_width - arrow_space;
            let value = if pane_caption.is_some()
                && value_width < 112. * scale
                && value == "Project default"
            {
                "Default"
            } else {
                value
            };
            self.settings_line(
                scale,
                pane_caption.unwrap_or(caption),
                stacked_caption.unwrap_or(Rect {
                    width: if c == Control::CustomTemplate {
                        // Share the value's leading inset without moving the value.
                        caption_width + 18. * scale
                    } else {
                        caption_width
                    },
                    ..r
                }),
                CHROME_SUB_FONT_SIZE_LOGICAL,
                theme.text_muted,
                false,
                false,
            );
            let shortened_agent;
            let value = if c == Control::StatusAgentPane
                && let Some((name, suffix)) = value.rsplit_once(" · ")
            {
                let columns = ((value_width - 22. * scale) / glyph_width).floor().max(1.) as usize;
                shortened_agent = label_with_trailing_detail(name, suffix, columns);
                &shortened_agent
            } else {
                value
            };
            self.settings_line(
                scale,
                value,
                Rect::new(r.x + caption_width, r.y, value_width, r.height),
                if c == Control::CustomTemplate {
                    MODAL_BUTTON_FONT_SIZE_LOGICAL
                } else {
                    CHROME_FONT_SIZE_LOGICAL
                },
                color,
                false,
                false,
            );
            return true;
        }
        false
    }

    /// Draws a picker option or a status clear row. Returns false for other controls.
    fn render_list_option(
        &mut self,
        cx: &SettingsCx<'_>,
        deferred: &mut DeferredIcons,
        c: Control,
        r: Rect,
        label: &str,
        color: crate::theme::Rgba,
    ) -> bool {
        let SettingsCx { dialog, scale, .. } = *cx;
        if let Some(selected) = dialog.picker_option_selected(c) {
            if selected {
                deferred.navigation_icons.push((
                    WorkbenchIcon::Check,
                    Rect::new(r.x + 11. * scale, r.y, 14. * scale, r.height),
                    color,
                ));
            }
            let inset = 21. * scale;
            self.settings_line(
                scale,
                label,
                Rect::new(r.x + inset, r.y, r.width - inset, r.height),
                MODAL_BUTTON_FONT_SIZE_LOGICAL,
                color,
                false,
                false,
            );
            return true;
        }
        if matches!(
            c,
            Control::ClearListedStatus(_) | Control::ClearAllStatusSources
        ) {
            let inset = 21. * scale;
            deferred.navigation_icons.push((
                WorkbenchIcon::Close,
                Rect::new(r.x + 11. * scale, r.y, 14. * scale, r.height),
                color,
            ));
            self.settings_line(
                scale,
                label,
                Rect::new(r.x + inset, r.y, r.width - inset, r.height),
                MODAL_BUTTON_FONT_SIZE_LOGICAL,
                color,
                false,
                false,
            );
            return true;
        }
        if matches!(c, Control::DropArgument(_)) {
            deferred
                .navigation_icons
                .push((WorkbenchIcon::Close, r, color));
            return true;
        }
        false
    }

    fn render_icon_action(
        &mut self,
        cx: &SettingsCx<'_>,
        deferred: &mut DeferredIcons,
        c: Control,
        r: Rect,
        mut label: String,
        color: crate::theme::Rgba,
    ) {
        let SettingsCx {
            dialog,
            scale,
            compact_elements,
            ..
        } = *cx;
        let dpi = self.scale_factor;
        let read_only = dialog.is_read_only_text(c);
        let base = c.element_base();
        match base {
            Control::CustomElementPrev => label = "Previous".into(),
            Control::CustomElementNext => label = "Next".into(),
            Control::CustomElementRemove if compact_elements => label = "Remove".into(),
            _ => {}
        }
        let icon = match base {
            Control::AddArgument => Some(WorkbenchIcon::Add),
            Control::Add
            | Control::AddAgent(_)
            | Control::CustomNew
            | Control::CustomElementAddLabel
            | Control::CustomElementAddStatus
            | Control::CustomElementAddCounter
            | Control::CustomElementAddProgress
            | Control::CustomElementAddButton => {
                if let Some(text) = label.strip_prefix("+ ") {
                    label = text.to_owned();
                }
                Some(WorkbenchIcon::Add)
            }
            Control::ReviewLibraryTemplate => Some(WorkbenchIcon::Folder),
            Control::CustomSharing | Control::ExportLibraryTemplate => Some(WorkbenchIcon::Sharing),
            Control::CustomEdit | Control::EditLibraryTemplate | Control::CustomKeepEditing => {
                Some(WorkbenchIcon::Edit)
            }
            Control::CustomOpenDefinition => Some(WorkbenchIcon::Output),
            Control::UseTemplate | Control::NewLibraryTemplate => Some(WorkbenchIcon::Add),
            Control::CustomInspect => Some(WorkbenchIcon::Output),
            Control::CustomDuplicate => Some(WorkbenchIcon::Copy),
            Control::CustomPin => Some(WorkbenchIcon::Pin),
            Control::CustomMove | Control::CustomElementEarlier => Some(WorkbenchIcon::ChevronUp),
            Control::CustomMoveLater | Control::CustomElementLater => {
                Some(WorkbenchIcon::ChevronDown)
            }
            Control::GoToWidgetElement => Some(WorkbenchIcon::Forward),
            Control::ToggleAllWidgetElements => Some(WorkbenchIcon::Split),
            Control::CustomRefresh | Control::RetryPresetLaunch => Some(WorkbenchIcon::Refresh),
            Control::Remove
            | Control::CustomRemove
            | Control::CustomElementRemove
            | Control::CustomDiscardDefinition
            | Control::CustomDiscardDraft
            | Control::RemoveLibraryTemplate => Some(WorkbenchIcon::Close),
            Control::ServiceWidget | Control::RunnerWidget => {
                if let Some(text) = label.strip_prefix("+ ") {
                    label = text.to_owned();
                    Some(WorkbenchIcon::Add)
                } else {
                    Some(WorkbenchIcon::Close)
                }
            }
            Control::Save | Control::CustomSave | Control::CustomSaveTemplate => {
                Some(WorkbenchIcon::Save)
            }
            Control::Launch if dialog.is_assignments_page() => None,
            Control::Launch | Control::LaunchCustomTerminal => Some(WorkbenchIcon::Launch),
            Control::Prev
            | Control::CustomBack
            | Control::StatusBack
            | Control::CustomElementPrev => Some(WorkbenchIcon::ChevronLeft),
            Control::Next | Control::CustomElementNext | Control::SelectAssignment(_) => {
                Some(WorkbenchIcon::ChevronRight)
            }
            Control::TogglePresetList | Control::TerminalLaunchAdvanced => {
                Some(if dialog.picker_expanded(c) == Some(true) {
                    WorkbenchIcon::ChevronUp
                } else {
                    WorkbenchIcon::ChevronDown
                })
            }
            Control::PublishStatus | Control::SetAgentStatus | Control::ApplyPreferenceFont => {
                Some(WorkbenchIcon::Check)
            }
            Control::ClearStatus => Some(WorkbenchIcon::Close),
            Control::CustomPreview => Some(WorkbenchIcon::Search),
            Control::LoadWidgetTemplate => Some(WorkbenchIcon::Copy),
            Control::CustomReloadDefinition | Control::WorkspaceLoadCurrent => {
                Some(WorkbenchIcon::History)
            }
            Control::DiagnosticRefresh | Control::DiagnosticCopy => {
                let icon = if c == Control::DiagnosticRefresh {
                    WorkbenchIcon::Refresh
                } else {
                    WorkbenchIcon::Copy
                };
                deferred.navigation_icons.push((icon, r, color));
                return;
            }
            Control::CustomApplyDefinition | Control::CustomApplyImport => {
                Some(WorkbenchIcon::Check)
            }
            Control::Cancel => Some(WorkbenchIcon::Close),
            _ if dialog.is_standard_button(c) => Some(WorkbenchIcon::ChevronRight),
            _ => None,
        };
        if let Some(icon) = icon {
            if compact_elements
                && matches!(
                    base,
                    Control::CustomElementEarlier | Control::CustomElementLater
                )
            {
                deferred.navigation_icons.push((icon, r, color));
            } else {
                deferred.labeled_actions.push((label, r, icon, color));
            }
            return;
        }
        if c.widget_appearance_group().is_some() {
            let font = MODAL_BUTTON_FONT_SIZE_LOGICAL * scale / dpi;
            self.push_modal_button(ChromeLineSpec {
                text: &label,
                left: r.x,
                top: r.y,
                max_w: (r.width - 8. * scale).max(0.),
                bounds: r,
                font_size_logical: font,
                line_height_logical: 1.4 * font,
                color,
                bold: false,
            });
            return;
        }
        self.settings_line(
            scale,
            &label,
            r,
            if read_only {
                CHROME_FONT_SIZE_LOGICAL
            } else {
                MODAL_BUTTON_FONT_SIZE_LOGICAL
            },
            color,
            false,
            !read_only && !matches!(c, Control::SelectWidget(_) | Control::SelectTemplate(_)),
        );
    }
}
