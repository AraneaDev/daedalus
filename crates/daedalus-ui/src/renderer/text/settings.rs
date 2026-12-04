use super::{
    AppState, CHROME_FONT_SIZE_LOGICAL, CHROME_SUB_FONT_SIZE_LOGICAL, ChromeLineSpec, Rect,
    TextRenderer, Theme,
};
use crate::layout::overlays::modal_choice_box;
use crate::renderer::workbench_icons::WorkbenchIcon;
use crate::settings::{
    Control, OUTPUT_CAPTION_FONT, OUTPUT_CODE_FONT, OUTPUT_INSET, OUTPUT_ROW, OUTPUT_VALUE_FONT,
    OutputRow, output_caption_width, wrapped_lines,
};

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

impl TextRenderer {
    pub(super) fn build_settings_items(&mut self, state: &AppState, theme: &Theme, w: f32, h: f32) {
        let dpi = self.scale_factor;
        let modal = state.settings.modal_rect(w, h, dpi);
        let dialog = &state.settings;
        let layout = dialog.layout(modal, dpi);
        let scale = layout.unit;
        let assignments = dialog.is_assignments_page();
        let assignment_caption_width = 136. * scale;
        let status_caption_width = (124. * scale).min(layout.section.width * 0.44);
        let preference_caption_width = (236. * scale).min(layout.section.width * 0.64);
        let editor_page = dialog.widget_editor_page();
        let widget_editor = editor_page.is_some();
        let compact_elements =
            editor_page == Some(Control::CustomElements) && layout.section.width / scale < 420.;
        let runner_output = dialog.is_runner_output();
        let output = dialog.is_standalone_output();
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
        let glyph_width =
            self.cell_w * (CHROME_FONT_SIZE_LOGICAL * scale) / (self.font_size_logical * dpi);
        let line =
            |renderer: &mut Self, text: &str, rect: Rect, size: f32, color, monospace, centered| {
                let inset = 11.0 * scale;
                let spec = ChromeLineSpec {
                    text,
                    left: rect.x + inset,
                    top: rect.y + (rect.height - size * 1.4 * scale) * 0.5,
                    max_w: (rect.width - 2.0 * inset).max(1.0),
                    bounds: rect,
                    font_size_logical: size * scale / dpi,
                    line_height_logical: size * 1.4 * scale / dpi,
                    color,
                    bold: false,
                };
                if monospace {
                    if let Some(item) = renderer.build_chrome_text_in_family(
                        spec,
                        false,
                        false,
                        glyphon::Family::Monospace,
                    ) {
                        renderer.modal_items.push(item);
                    }
                } else if centered {
                    renderer.push_modal_button(spec);
                } else {
                    renderer.push_modal_line(spec);
                }
            };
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
        } else if dialog.custom.sharing {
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
        line(
            self,
            &dialog.heading(),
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
            false,
            false,
        );
        if !position.is_empty() {
            line(
                self,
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
        let line_height = layout.guidance.height * 0.5;
        let diagnostic_hint = dialog
            .is_diagnostics_page()
            .then(|| {
                state
                    .hovered_diagnostic_action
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
            line(
                self,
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
        for group in &layout.pane_widget_groups {
            if let Some(heading) = group.heading {
                line(
                    self,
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
            line(
                self,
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
        let appearance_sample = layout
            .preview
            .and_then(|preview| dialog.appearance_sample(preview, scale));
        let mut output_actions = Vec::new();
        let mut navigation_icons = Vec::new();
        let mut navigation_labels = Vec::new();
        let mut labeled_actions = Vec::new();
        for &(c, r) in &layout.controls {
            if c == Control::CustomDetail(0) && layout.live_widget_preview.is_some() {
                continue;
            }
            let stacked_caption = layout
                .field_captions
                .iter()
                .find_map(|&(control, rect)| (c == control).then_some(rect));
            let pane_widget_caption_width = (120. * scale).min(r.width * 0.60);
            if c == Control::CloseSettings {
                output_actions.push((c, r, WorkbenchIcon::Close));
                continue;
            }
            if let Some(checked) = dialog.checkbox_checked(c) {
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
                    line(
                        self,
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
                line(
                    self,
                    &dialog.label(c),
                    Rect::new(r.x + inset, r.y, r.width - inset, r.height),
                    CHROME_FONT_SIZE_LOGICAL,
                    color,
                    false,
                    false,
                );
                continue;
            }
            if c == Control::RunnerRecipient {
                let caption_width = 110. * scale;
                let glyph_width = 14. * scale;
                let end_padding = 10. * scale;
                line(
                    self,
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
                line(
                    self,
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
                continue;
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
                    output_actions.push((c, r, icon));
                    continue;
                }
            }
            if dialog.is_widget_report_text(c) {
                continue;
            }
            if let Control::CustomDetail(index) = c
                && let Some(row) = dialog.output_row(index)
                && let Some(reading) = layout
                    .output_readings
                    .iter()
                    .find(|reading| reading.control == c)
            {
                use glyphon::Family;
                let paint = |renderer: &mut Self, text, rect: Rect, font, color, family| {
                    let width = rect.width - 2. * OUTPUT_INSET * scale;
                    if reading.first_line > 0
                        && reading.first_line
                            >= wrapped_lines(
                                text,
                                width,
                                font * scale,
                                OUTPUT_ROW * scale,
                                family == Family::Monospace,
                            )
                    {
                        return;
                    }
                    renderer.push_modal_wrapped_text(
                        ChromeLineSpec {
                            text,
                            left: rect.x + OUTPUT_INSET * scale,
                            top: rect.y,
                            max_w: width,
                            bounds: rect,
                            font_size_logical: font * scale / dpi,
                            line_height_logical: OUTPUT_ROW * scale / dpi,
                            color,
                            bold: false,
                        },
                        family,
                        reading.first_line,
                    );
                };
                match row {
                    OutputRow::Metadata(caption, value) => {
                        let width = output_caption_width(r.width, scale);
                        paint(
                            self,
                            caption,
                            Rect { width, ..r },
                            OUTPUT_CAPTION_FONT,
                            theme.text_muted,
                            Family::SansSerif,
                        );
                        paint(
                            self,
                            value,
                            Rect {
                                x: r.x + width,
                                width: r.width - width,
                                ..r
                            },
                            OUTPUT_VALUE_FONT,
                            theme.text_primary,
                            Family::SansSerif,
                        );
                    }
                    OutputRow::Heading(title) => paint(
                        self,
                        title,
                        r,
                        OUTPUT_VALUE_FONT,
                        theme.text_primary,
                        Family::SansSerif,
                    ),
                    OutputRow::Code(text) => paint(
                        self,
                        text,
                        r,
                        OUTPUT_CODE_FONT,
                        theme.text_primary,
                        Family::Monospace,
                    ),
                }
                continue;
            }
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
                navigation_icons.push((
                    icon,
                    Rect::new(r.x + 11. * scale, r.y, 14. * scale, r.height),
                    theme.text_muted,
                ));
                line(
                    self,
                    title,
                    Rect::new(r.x + indent, r.y, r.width - indent, r.height),
                    CHROME_FONT_SIZE_LOGICAL,
                    theme.text_primary,
                    false,
                    false,
                );
                continue;
            }
            let selected = dialog.page_selected(c);
            if let Some(icon) = navigation_icon(c) {
                let inset = if layout.rail.is_some() { 9. } else { 5. } * scale;
                let color = if !dialog.enabled(c) {
                    theme.text_muted
                } else if selected {
                    theme.border_focused
                } else {
                    theme.text_primary
                };
                navigation_icons.push((
                    icon,
                    Rect::new(r.x + inset, r.y, 14. * scale, r.height),
                    color,
                ));
                navigation_labels.push((dialog.label(c), r, inset + 21. * scale, color));
                continue;
            }

            if let Some(caption) = c.field_label() {
                if c.is_text_editor() {
                    let caption_height = crate::settings::DEFINITION_CAPTION_HEIGHT * scale;
                    line(
                        self,
                        &caption,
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
                        line(
                            self,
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
                    continue;
                }
                let caption_width = if stacked_caption.is_some() {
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
                        crate::settings::Control::CustomRoot => {
                            caption.chars().count() as f32 * 8.0 + 24.0
                        }
                        Control::CustomAdvancedField(
                            crate::settings::AdvancedField::PrimaryAction,
                        ) => 136.,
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
                };
                let value = Rect::new(r.x + caption_width, r.y, r.width - caption_width, r.height);
                let columns = ((value.width - 22.0 * scale) / glyph_width).max(1.0) as usize;
                if matches!(c, Control::Argument(_)) {
                    line(
                        self,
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
                        line(
                            self,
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
                    continue;
                }
                let display = dialog.visible_label(c, columns + caption.len() + 3);
                let value_text = display
                    .strip_prefix(&format!("{caption}   "))
                    .unwrap_or(&display);
                let placeholder = c.field_placeholder();
                let code = placeholder.is_some() || c == Control::CustomArguments;
                let visible_caption = match c {
                    Control::CustomPaneWidgetPreset(_) => "Custom preset",
                    Control::ServiceLabel | Control::RunnerLabel => "Label",
                    _ => &caption,
                };
                line(
                    self,
                    visible_caption,
                    stacked_caption.unwrap_or(Rect::new(r.x, r.y, caption_width, r.height)),
                    CHROME_SUB_FONT_SIZE_LOGICAL,
                    theme.text_muted,
                    false,
                    false,
                );
                line(
                    self,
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
                    line(
                        self,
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
                continue;
            }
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
                label = super::label_with_trailing_detail(name, suffix, columns);
            }
            let picker = dialog.picker_expanded(c).filter(|_| c.picker() == Some(c));
            if let Some(expanded) = picker {
                let icon = if expanded {
                    WorkbenchIcon::ChevronUp
                } else {
                    WorkbenchIcon::ChevronDown
                };
                navigation_icons.push((
                    icon,
                    Rect::new(r.right() - 24. * scale, r.y, 14. * scale, r.height),
                    theme.text_muted,
                ));
            }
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
            let aligned_preferences =
                matches!(c, Control::PreferenceTheme | Control::PreferenceAgent);
            let aligned_widget = matches!(
                c.element_base(),
                Control::CustomTemplate
                    | Control::CustomOutput
                    | Control::CustomPrimaryAction
                    | Control::CustomElementTarget
                    | Control::CustomElementType
                    | Control::CustomElementAction
            );
            let arrow_space = if c == Control::CustomTemplate {
                // The shared text inset supplies the rest of the space before the chevron.
                13. * scale
            } else if picker.is_some() {
                22. * scale
            } else {
                0.
            };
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
                line(
                    self,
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
                    let columns =
                        ((value_width - 22. * scale) / glyph_width).floor().max(1.) as usize;
                    shortened_agent = super::label_with_trailing_detail(name, suffix, columns);
                    &shortened_agent
                } else {
                    value
                };
                line(
                    self,
                    value,
                    Rect::new(r.x + caption_width, r.y, value_width, r.height),
                    if c == Control::CustomTemplate {
                        super::MODAL_BUTTON_FONT_SIZE_LOGICAL
                    } else {
                        CHROME_FONT_SIZE_LOGICAL
                    },
                    color,
                    false,
                    false,
                );
                continue;
            }
            if picker.is_some() {
                line(
                    self,
                    &label,
                    Rect {
                        width: r.width - arrow_space,
                        ..r
                    },
                    super::MODAL_BUTTON_FONT_SIZE_LOGICAL,
                    color,
                    false,
                    false,
                );
                continue;
            }
            if let Some(selected) = dialog.picker_option_selected(c) {
                if selected {
                    navigation_icons.push((
                        WorkbenchIcon::Check,
                        Rect::new(r.x + 11. * scale, r.y, 14. * scale, r.height),
                        color,
                    ));
                }
                let inset = 21. * scale;
                line(
                    self,
                    &label,
                    Rect::new(r.x + inset, r.y, r.width - inset, r.height),
                    super::MODAL_BUTTON_FONT_SIZE_LOGICAL,
                    color,
                    false,
                    false,
                );
                continue;
            }
            if matches!(
                c,
                Control::ClearListedStatus(_) | Control::ClearAllStatusSources
            ) {
                let inset = 21. * scale;
                navigation_icons.push((
                    WorkbenchIcon::Close,
                    Rect::new(r.x + 11. * scale, r.y, 14. * scale, r.height),
                    color,
                ));
                line(
                    self,
                    &label,
                    Rect::new(r.x + inset, r.y, r.width - inset, r.height),
                    super::MODAL_BUTTON_FONT_SIZE_LOGICAL,
                    color,
                    false,
                    false,
                );
                continue;
            }
            if matches!(c, Control::DropArgument(_)) {
                navigation_icons.push((WorkbenchIcon::Close, r, color));
                continue;
            }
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
                | Control::Agy
                | Control::Claude
                | Control::Codex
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
                Control::CustomSharing | Control::ExportLibraryTemplate => {
                    Some(WorkbenchIcon::Sharing)
                }
                Control::CustomEdit | Control::EditLibraryTemplate | Control::CustomKeepEditing => {
                    Some(WorkbenchIcon::Edit)
                }
                Control::CustomOpenDefinition => Some(WorkbenchIcon::Output),
                Control::UseTemplate | Control::NewLibraryTemplate => Some(WorkbenchIcon::Add),
                Control::CustomInspect => Some(WorkbenchIcon::Output),
                Control::CustomDuplicate => Some(WorkbenchIcon::Copy),
                Control::CustomPin => Some(WorkbenchIcon::Pin),
                Control::CustomMove | Control::CustomElementEarlier => {
                    Some(WorkbenchIcon::ChevronUp)
                }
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
                Control::Launch if r.width < 150. * scale && dialog.is_assignments_page() => None,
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
                    navigation_icons.push((icon, r, color));
                    continue;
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
                    navigation_icons.push((icon, r, color));
                } else {
                    labeled_actions.push((label, r, icon, color));
                }
                continue;
            }
            if c.widget_appearance_group().is_some() {
                let font = super::MODAL_BUTTON_FONT_SIZE_LOGICAL * scale / dpi;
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
                continue;
            }
            line(
                self,
                &label,
                r,
                if read_only {
                    CHROME_FONT_SIZE_LOGICAL
                } else {
                    super::MODAL_BUTTON_FONT_SIZE_LOGICAL
                },
                color,
                false,
                !read_only && !matches!(c, Control::SelectWidget(_) | Control::SelectTemplate(_)),
            );
        }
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
                line(
                    self,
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
        }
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
        if let Some(icon) = section_icon {
            let rect = Rect::new(
                section_left + 11. * scale,
                section.y,
                14. * scale,
                section.height,
            );
            self.modal_icon(icon, rect, 14. * scale, theme.text_primary);
        }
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
            if let Some(mut item) = self.build_chrome_text(spec, false, true) {
                let text_height = item.buffer.layout_runs().count() as f32 * line_height;
                item.top += (rect.height - text_height) * 0.5;
                self.modal_items.push(item);
            }
        }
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

    fn push_modal_wrapped_text(
        &mut self,
        spec: ChromeLineSpec<'_>,
        family: glyphon::Family<'_>,
        first_line: usize,
    ) {
        use glyphon::cosmic_text::{Ellipsize, Scroll};
        if let Some(item) =
            self.build_chrome_text_with(spec, false, true, family, |buffer, attrs, shaping| {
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
        let Some(mut item) = self.build_chrome_item(spec, true) else {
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
