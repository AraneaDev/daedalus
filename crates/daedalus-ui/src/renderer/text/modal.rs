use super::TextRenderer;
use super::{
    AppState, CHROME_FONT_SIZE_LOGICAL, CHROME_LINE_HEIGHT_LOGICAL, CHROME_SUB_FONT_SIZE_LOGICAL,
    CHROME_SUB_LINE_HEIGHT_LOGICAL, ChromeLineSpec, ChromeText, MODAL_TITLE_FONT_SIZE_LOGICAL,
    MODAL_TITLE_LINE_HEIGHT_LOGICAL, Rect, Theme, label_with_trailing_detail,
};
use crate::layout::modal_header_content;
use crate::layout::overlays::close_modal_metrics;
use crate::layout::picker::{ChoicePickerLayout, choice_picker_layout};
use crate::renderer::workbench_icons::WorkbenchIcon;
use crate::state::FailureRecipients;
use crate::theme;

pub(super) enum PickerKind {
    Preset,
    ReplacePreset,
    Action,
    Global,
    Sessions,
    PasteImage,
    TerminalActions,
    SavedRunners,
    WorkspaceActions,
    Plugins,
    Automation,
    Recovery,
    Files,
    WorkspaceActivity,
    Recipient,
    ReportRecipient,
}

impl PickerKind {
    pub(super) fn icon(&self) -> WorkbenchIcon {
        match self {
            Self::Preset
            | Self::ReplacePreset
            | Self::Action
            | Self::SavedRunners
            | Self::WorkspaceActions => WorkbenchIcon::Launch,
            Self::Global => WorkbenchIcon::CommandSearch,
            Self::Sessions => WorkbenchIcon::Split,
            Self::PasteImage => WorkbenchIcon::Image,
            Self::TerminalActions => WorkbenchIcon::TerminalActions,
            Self::Plugins => WorkbenchIcon::Settings,
            Self::Automation => WorkbenchIcon::Branch,
            Self::Recovery => WorkbenchIcon::History,
            Self::Files => WorkbenchIcon::Folder,
            Self::WorkspaceActivity => WorkbenchIcon::Activity,
            Self::Recipient | Self::ReportRecipient => WorkbenchIcon::Forward,
        }
    }

    pub(super) fn labels(&self, compact: bool) -> (&'static str, &'static str) {
        match self {
            Self::Preset if compact => ("Add agent", "Enter · Shift+Enter replaces"),
            Self::Preset => ("Add agent", "Enter adds · Shift+Enter replaces"),
            Self::ReplacePreset => ("Replace agent", "Enter replaces · Esc"),
            Self::Action => ("Project actions", "↑↓ choose · Enter runs · Esc"),
            Self::Global => ("Command palette", "Search commands"),
            Self::PasteImage => ("Paste PNG path", "Upload to daemon · No Enter key"),
            Self::Sessions => ("Workspace sessions", "↑↓ choose · Enter confirms · Esc"),
            Self::TerminalActions => ("Terminal actions", "↑↓ choose · Enter confirms · Esc"),
            Self::SavedRunners => ("Saved runners", "↑↓ choose · Enter starts · Esc"),
            Self::WorkspaceActions => ("Workspace actions", "↑↓ choose · Enter opens · Esc"),
            Self::Plugins => ("Local plugins", "↑↓ choose · Enter selects · Esc"),
            Self::Automation if compact => ("Automation", "↑↓ choose · Enter · Esc"),
            Self::Automation => ("Automation and helpers", "↑↓ scroll · Enter selects · Esc"),
            Self::Recovery => ("Recovery", "↑↓ scroll · Enter selects · Esc"),
            Self::Files => ("Files", "↑↓ scroll · Enter opens · Esc"),
            Self::WorkspaceActivity => ("Workspace activity", "↑↓ scroll · Enter opens · Esc"),
            Self::Recipient => (
                "Send failure to agent",
                "Command, output, Git · Enter sends",
            ),
            Self::ReportRecipient => (
                "Choose failure recipient",
                "↑↓ choose · Enter selects · Esc",
            ),
        }
    }
}

fn dialog_title_scale(height_scale: f32, text_width: f32) -> f32 {
    // Allow room for the label in very narrow windows, while keeping the
    // normal size when only the controls below the title need to shrink.
    let width_scale = (text_width / 180.).max(height_scale * 0.5);
    height_scale.min(width_scale)
}

fn picker_hint<'a>(
    text: &'a str,
    layout: &ChoicePickerLayout,
    device_scale: f32,
    theme: &Theme,
) -> ChromeLineSpec<'a> {
    let font_scale = layout.unit / device_scale;
    let header = modal_header_content(layout.title(), device_scale);
    ChromeLineSpec {
        text,
        left: header.x,
        top: layout.title().bottom() + 6. * layout.unit,
        max_w: header.width.max(1.),
        bounds: layout.modal,
        font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL * font_scale,
        line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL * font_scale,
        color: theme.text_muted,
        bold: false,
    }
}

impl TextRenderer {
    pub(super) fn modal_icon(
        &mut self,
        icon: WorkbenchIcon,
        rect: Rect,
        size: f32,
        color: theme::Rgba,
    ) {
        let size = size.min(rect.width).min(rect.height).round();
        if size < 4.0 {
            return;
        }
        self.modal_glyphs.push(glyphon::CustomGlyph {
            id: icon as u16,
            left: rect.x + (rect.width - size) * 0.5,
            top: rect.y + (rect.height - size) * 0.5,
            width: size,
            height: size,
            color: Some(color.to_glyphon_color()),
            snap_to_physical_pixel: true,
            metadata: 0,
        });
    }

    pub(super) fn push_dialog_title(
        &mut self,
        text: &str,
        icon: WorkbenchIcon,
        header: Rect,
        color: theme::Rgba,
        trailing_width: f32,
    ) {
        let content = modal_header_content(header, self.scale_factor);
        let height_scale = self
            .scale_factor
            .min(content.height / MODAL_TITLE_LINE_HEIGHT_LOGICAL);
        let icon_width = (14. * self.scale_factor)
            .min(content.height.floor())
            .min(content.width);
        let icon_size = icon_width.round();
        // Glyphon snaps the icon to physical pixels. Center the text on that same row.
        let icon_top = (content.y + (content.height - icon_size) / 2.).round();
        let icon_rect = Rect::new(content.x, icon_top, icon_size, icon_size);
        // Match the browser's combined icon width and gap before snapping the title.
        let left = (content.x + icon_width + 7. * self.scale_factor).round();
        let max_w = (content.right() - trailing_width - left).max(0.);
        let scale = dialog_title_scale(height_scale, max_w);
        let line_height = MODAL_TITLE_LINE_HEIGHT_LOGICAL * scale;
        self.modal_icon(icon, icon_rect, icon_size, color);
        self.push_modal_line(ChromeLineSpec {
            text,
            left,
            top: icon_rect.y + (icon_rect.height - line_height) / 2.,
            max_w,
            bounds: content,
            font_size_logical: MODAL_TITLE_FONT_SIZE_LOGICAL * scale / self.scale_factor,
            line_height_logical: line_height / self.scale_factor,
            color,
            bold: false,
        });
    }

    pub(super) fn build_picker_header(
        &mut self,
        layout: &ChoicePickerLayout,
        theme: &Theme,
        kind: PickerKind,
        trailing_width: f32,
        reviewed_impact: Option<&str>,
    ) {
        let (title, hint) = kind.labels(layout.unit < self.scale_factor);
        self.push_dialog_title(
            title,
            kind.icon(),
            layout.title(),
            theme.text_primary,
            trailing_width,
        );
        self.push_modal_line(picker_hint(
            reviewed_impact.unwrap_or(hint),
            layout,
            self.scale_factor,
            theme,
        ));
    }

    pub(super) fn build_failure_recipient_items(
        &mut self,
        state: &AppState,
        choices: &FailureRecipients,
        theme: &Theme,
        screen_w: f32,
        screen_h: f32,
    ) {
        let s = self.scale_factor;
        let layout = choice_picker_layout(
            screen_w,
            screen_h,
            s,
            choices.agents.len(),
            choices.selected,
            false,
        );
        let kind = if choices.report_revision.is_some() {
            PickerKind::ReportRecipient
        } else {
            PickerKind::Recipient
        };
        self.build_picker_header(&layout, theme, kind, 0., None);
        let s = layout.unit;
        let font_scale = s / self.scale_factor;
        for (row, index) in layout.visible.clone().enumerate() {
            let rect = layout.row(row);
            let selected = choices.selected == index;
            let pane = choices.agents[index];
            let max_w = (rect.width - 20. * s).max(1.);
            let glyph_width =
                self.cell_w * CHROME_FONT_SIZE_LOGICAL * font_scale / self.font_size_logical;
            let label = label_with_trailing_detail(
                state.recipient_name(pane),
                &pane.short(),
                (max_w / glyph_width) as usize,
            );
            self.push_modal_line(ChromeLineSpec {
                text: &label,
                left: rect.x + 10.0 * s,
                top: rect.y + (rect.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
                max_w,
                bounds: rect,
                font_size_logical: CHROME_FONT_SIZE_LOGICAL * font_scale,
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL * font_scale,
                color: if selected {
                    theme.text_primary
                } else {
                    theme.text_muted
                },
                bold: false,
            });
        }
    }

    pub(super) fn build_release_notes_items(
        &mut self,
        notes: &crate::state::ReleaseNotes,
        theme: &Theme,
        width: f32,
        height: f32,
    ) {
        let (modal, [_, close]) =
            crate::layout::overlays::confirmation_rects(width, height, self.scale_factor);
        let metrics = close_modal_metrics(modal, self.scale_factor);
        let s = metrics.scale;
        let header = metrics.header(modal);
        self.push_dialog_title(
            &notes.title,
            WorkbenchIcon::History,
            header,
            theme.text_primary,
            0.,
        );
        let y = header.bottom() + 8. * s;
        let bounds = Rect::new(
            modal.x + 14. * s,
            y,
            modal.width - 28. * s,
            close.y - y - 8. * s,
        );
        if bounds.height >= CHROME_LINE_HEIGHT_LOGICAL * s && bounds.width > 0. {
            self.release_notes_limit =
                self.scrollable_text(&notes.text, bounds, notes.scroll, s, theme);
        }
        self.modal_icon_button("Close", close, WorkbenchIcon::Close, s, theme.text_primary);
    }

    fn scrollable_text(
        &mut self,
        target: &str,
        target_bounds: Rect,
        scroll_row: usize,
        s: f32,
        theme: &Theme,
    ) -> Option<usize> {
        let font_scale = s / self.scale_factor;
        let line_height = CHROME_LINE_HEIGHT_LOGICAL * s;
        let full_bounds = Rect {
            height: (target.chars().count() as f32 * line_height).max(target_bounds.height),
            ..target_bounds
        };
        if let Some(mut item) = self.build_chrome_text(
            ChromeLineSpec {
                text: target,
                left: target_bounds.x,
                top: target_bounds.y,
                max_w: target_bounds.width,
                bounds: full_bounds,
                color: theme.text_primary,
                bold: false,
                font_size_logical: CHROME_FONT_SIZE_LOGICAL * font_scale,
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL * font_scale,
            },
            ChromeText::WRAP,
        ) {
            let total_rows = item.buffer.layout_runs().count();
            let mut visible_bounds = target_bounds;
            let hint_height = CHROME_SUB_LINE_HEIGHT_LOGICAL * s;
            let fits_hint = target_bounds.height >= line_height + hint_height;
            if fits_hint && total_rows as f32 * line_height > target_bounds.height {
                visible_bounds.height -= hint_height;
            }
            let visible_rows = (visible_bounds.height / line_height).floor().max(1.) as usize;
            visible_bounds.height = visible_bounds.height.min(visible_rows as f32 * line_height);
            let limit = total_rows.saturating_sub(visible_rows);
            let first_row = scroll_row.min(limit);
            item.top -= first_row as f32 * line_height;
            item.bounds = super::rect_to_bounds(visible_bounds);
            self.modal_items.push(item);
            if fits_hint && limit > 0 {
                let hint = format!(
                    "{}–{} of {} lines · ↑↓",
                    first_row + 1,
                    first_row + visible_rows,
                    total_rows
                );
                self.push_modal_line(ChromeLineSpec {
                    text: &hint,
                    left: target_bounds.x,
                    top: visible_bounds.bottom(),
                    bounds: target_bounds,
                    max_w: target_bounds.width,
                    color: theme.text_muted,
                    bold: false,
                    font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL * font_scale,
                    line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL * font_scale,
                });
            }
            return Some(limit);
        }
        None
    }

    pub(super) fn build_local_action_items(
        &mut self,
        prompt: &daedalus_proto::actions_v2::client_local::Prompt,
        scroll_row: usize,
        theme: &Theme,
        width: f32,
        height: f32,
    ) {
        let (modal, [decline, approve]) =
            crate::layout::overlays::local_action_rects(width, height, self.scale_factor);
        let metrics = close_modal_metrics(modal, self.scale_factor);
        let s = metrics.scale;
        let pad = if metrics.compact { 10.0 } else { 16.0 } * s;
        let title = prompt.title();
        let target = prompt.target();
        let header_bottom = metrics.header(modal).bottom();
        let body_top = header_bottom + 8.0 * s;
        let target_top = body_top + 25.0 * s;
        let inner_width = modal.width - 2.0 * pad;
        let target_bounds = Rect::new(
            modal.x + pad,
            target_top,
            inner_width,
            (decline.y - target_top - 8.0 * s).max(0.0),
        );
        let font_scale = s / self.scale_factor;
        self.push_dialog_title(
            &title,
            WorkbenchIcon::Warning,
            metrics.header(modal),
            theme.text_primary,
            0.,
        );
        self.push_modal_line(ChromeLineSpec {
            text: prompt.requester_label(),
            top: body_top,
            color: theme.text_muted,
            bold: false,
            left: modal.x + pad,
            max_w: inner_width,
            bounds: modal,
            font_size_logical: CHROME_FONT_SIZE_LOGICAL * font_scale,
            line_height_logical: CHROME_LINE_HEIGHT_LOGICAL * font_scale,
        });
        self.local_prompt_scroll_limit = self
            .scrollable_text(&target, target_bounds, scroll_row, s, theme)
            .unwrap_or_default();
        self.modal_icon_button(
            "Decline",
            decline,
            WorkbenchIcon::Close,
            s,
            theme.text_primary,
        );
        self.modal_icon_button(
            prompt.approval_label(),
            approve,
            WorkbenchIcon::Check,
            s,
            theme.border_focused,
        );
    }
}

#[cfg(test)]
mod picker_tests {
    use super::*;
    use crate::agent_preset::AgentPreset;
    use glyphon::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};

    #[test]
    fn picker_shortcuts_fit_the_compact_header_above_the_first_row() {
        let mut fonts = FontSystem::new();
        let mut text_width = |text, size, line_height| {
            let mut buffer = Buffer::new(&mut fonts, Metrics::new(size, line_height));
            buffer.set_text(
                text,
                &Attrs::new().family(Family::SansSerif),
                Shaping::Advanced,
                None,
            );
            buffer.shape_until_scroll(&mut fonts, false);
            buffer.layout_runs().next().unwrap().line_w
        };
        for (width, height, scale) in [(320., 144., 1.), (640., 288., 2.), (300., 96., 2.)] {
            let layout =
                choice_picker_layout(width, height, scale, AgentPreset::ALL.len(), 3, false);
            let row = layout.row(0);
            let unit = layout.unit;
            for kind in [
                PickerKind::Preset,
                PickerKind::ReplacePreset,
                PickerKind::Action,
                PickerKind::Sessions,
                PickerKind::TerminalActions,
                PickerKind::SavedRunners,
                PickerKind::WorkspaceActions,
                PickerKind::Automation,
                PickerKind::Recovery,
                PickerKind::WorkspaceActivity,
                PickerKind::Recipient,
                PickerKind::ReportRecipient,
            ] {
                let (title, hint) = kind.labels(unit < scale);
                let hint = picker_hint(hint, &layout, scale, &Theme::dark());
                // The hint stands clear of the rule below the title.
                assert!(hint.top - layout.title().bottom() >= 5. * unit);
                assert!(hint.top + hint.line_height_logical * scale <= row.y);
                let content = modal_header_content(layout.title(), scale);
                let height_scale = scale.min(content.height / MODAL_TITLE_LINE_HEIGHT_LOGICAL);
                let trailing = match kind {
                    PickerKind::Recipient | PickerKind::ReportRecipient => 0.,
                    _ => layout.close().width,
                };
                let header_text_width = content.width
                    - (14. * scale).min(content.height).round()
                    - (7. * scale).round()
                    - trailing;
                let title_scale = dialog_title_scale(height_scale, header_text_width);
                let width = text_width(
                    title,
                    MODAL_TITLE_FONT_SIZE_LOGICAL * title_scale,
                    MODAL_TITLE_LINE_HEIGHT_LOGICAL * title_scale,
                );
                assert!(
                    width <= header_text_width,
                    "{title}: {width} > {header_text_width}"
                );
                let width = text_width(
                    hint.text,
                    hint.font_size_logical * scale,
                    hint.line_height_logical * scale,
                );
                assert!(
                    width <= hint.max_w,
                    "{}: {width} > {}",
                    hint.text,
                    hint.max_w
                );
            }
            assert!(
                PickerKind::Preset
                    .labels(unit < scale)
                    .1
                    .contains("Shift+Enter")
            );
        }
    }
}
