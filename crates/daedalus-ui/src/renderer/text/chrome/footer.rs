use super::{
    AppState, CHROME_LINE_HEIGHT_LOGICAL, CHROME_SUB_FONT_SIZE_LOGICAL, ChromeLineSpec,
    TextRenderer, Theme, WorkspaceLayout,
};
use crate::layout::footer::{
    WidgetFooterCellKind, WidgetFooterRow, widget_status_text_inset, widget_text_inset,
};
use crate::renderer::footer_widget::{FooterWidget, status_color};
use daedalus_proto::workbench::{WidgetDensity, WidgetStatusPresentation, WidgetStyle};

impl TextRenderer {
    pub(super) fn build_footer_text(
        &mut self,
        state: &AppState,
        layout: &WorkspaceLayout,
        theme: &Theme,
    ) {
        let s = self.scale_factor;
        for (preset, button) in layout.cargo_buttons(s) {
            self.push_chrome_button(ChromeLineSpec {
                text: preset.label(),
                bounds: button,
                left: button.x + 4. * s,
                top: button.y + (button.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
                max_w: (button.width - 8. * s).max(1.),
                font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL,
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
                color: theme.border_focused,
                bold: true,
            });
        }
        for &(index, bounds) in &layout.widget_buttons {
            if let Some(row) = layout.widget_row(index) {
                self.build_widget_row_text(row, theme);
                continue;
            }
            let widget = FooterWidget::get(state, index);
            let style = widget
                .as_ref()
                .map_or(WidgetStyle::default(), FooterWidget::style);
            let title = widget
                .as_ref()
                .map_or_else(|| "More widgets".into(), FooterWidget::title);
            let text_inset = widget.as_ref().map_or_else(
                || widget_text_inset(WidgetDensity::Standard),
                FooterWidget::text_inset,
            );
            let inset = if widget
                .as_ref()
                .is_some_and(FooterWidget::shows_status_light)
            {
                widget_status_text_inset(text_inset)
            } else {
                text_inset
            } * s;
            let color = match (style, widget.as_ref()) {
                (WidgetStyle::Badge, Some(widget)) => {
                    widget.status_color(theme, theme.text_primary)
                }
                (WidgetStyle::Led, Some(widget))
                    if widget.status_presentation() == WidgetStatusPresentation::Text =>
                {
                    widget.status_color(theme, theme.text_primary)
                }
                _ => theme.text_primary,
            };
            let spec = ChromeLineSpec {
                text: &title,
                bounds,
                left: bounds.x + inset,
                top: bounds.y + (bounds.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
                max_w: (bounds.width - inset - text_inset * s).max(1.),
                font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL,
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
                color,
                bold: style == WidgetStyle::Button
                    || widget.is_some_and(|widget| widget.action.is_some()),
            };
            if style == WidgetStyle::Led {
                self.push_chrome_line(spec);
            } else {
                self.push_chrome_button(spec);
            }
        }
    }

    fn build_widget_row_text(&mut self, row: &WidgetFooterRow, theme: &Theme) {
        let scale = self.scale_factor;
        let trailing = row.text_inset * scale;
        for cell in &row.cells {
            if matches!(cell.kind, WidgetFooterCellKind::Status(_))
                && row.status == WidgetStatusPresentation::Light
            {
                continue;
            }
            let bounds = cell.bounds;
            let leading = cell.kind.leading_text_inset(row.text_inset, row.status) * scale;
            let button = matches!(cell.kind, WidgetFooterCellKind::Button);
            let progress = matches!(cell.kind, WidgetFooterCellKind::Progress { .. });
            let color = match cell.kind {
                WidgetFooterCellKind::Status(level) => {
                    status_color(level, theme, theme.text_primary)
                }
                _ => theme.text_primary,
            };
            let placeholder;
            let text = if matches!(
                cell.kind,
                WidgetFooterCellKind::Counter | WidgetFooterCellKind::Progress { value: None, .. }
            ) && let Some(label) = cell.text.strip_suffix(": Unavailable")
            {
                placeholder = format!("{label}: —");
                &placeholder
            } else {
                &cell.text
            };
            let spec = ChromeLineSpec {
                text,
                bounds,
                left: bounds.x + leading,
                top: bounds.y + (bounds.height - CHROME_LINE_HEIGHT_LOGICAL * scale) * 0.5
                    - if progress { 3. * scale } else { 0. },
                max_w: bounds.width - leading - trailing,
                font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL,
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
                color,
                bold: button || matches!(cell.kind, WidgetFooterCellKind::Text),
            };
            if button {
                self.push_chrome_button(spec);
            } else {
                self.push_chrome_line(spec);
            }
        }
    }
}
