use super::{
    AppState, CHROME_LINE_HEIGHT_LOGICAL, CHROME_SUB_FONT_SIZE_LOGICAL, ChromeLineSpec,
    TextRenderer, Theme, WorkspaceLayout,
};
use crate::layout::footer::{
    WidgetFooterCellKind, WidgetFooterRow, widget_status_text_inset, widget_text_inset,
};
use crate::renderer::footer_widget::{FooterWidget, status_color};
use daedalus_proto::workbench::{WidgetDensity, WidgetStatusPresentation};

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
                bold: false,
            });
        }
        for &(index, bounds) in &layout.widget_buttons {
            if let Some(row) = layout.widget_row(index) {
                self.build_widget_row_text(row, theme);
                continue;
            }
            let widget = FooterWidget::get(state, index);
            let items = self.standalone_widget_text(widget.as_ref(), bounds, theme, s);
            self.chrome_items.extend(items.into_iter().flatten());
        }
    }

    pub(in crate::renderer::text) fn standalone_widget_text(
        &mut self,
        widget: Option<&FooterWidget<'_>>,
        bounds: crate::layout::Rect,
        theme: &Theme,
        s: f32,
    ) -> [Option<crate::renderer::text::ChromeTextItem>; 2] {
        let title = widget.map_or_else(|| "More widgets".into(), FooterWidget::title);
        let text_inset = widget.map_or_else(
            || widget_text_inset(WidgetDensity::Standard),
            FooterWidget::text_inset,
        );
        let light = widget.is_some_and(FooterWidget::shows_status_light);
        let inset = if light {
            widget_status_text_inset(text_inset)
        } else {
            text_inset
        } * s;
        let color = widget.map_or(theme.text_primary, |widget| widget.text_color(theme));
        let spec = ChromeLineSpec {
            text: &title,
            bounds,
            left: bounds.x + inset,
            top: bounds.y + (bounds.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
            max_w: (bounds.width - inset - text_inset * s).max(1.),
            font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL * s / self.scale_factor,
            line_height_logical: CHROME_LINE_HEIGHT_LOGICAL * s / self.scale_factor,
            color,
            bold: false,
        };
        let status = widget.and_then(|widget| widget.status_text(theme));
        let label = self.build_chrome_item(spec, status.is_none() && !light);
        let detail = status.and_then(|(text, color)| {
            let width = label.as_ref()?.buffer.layout_runs().next()?.line_w;
            let status_inset = width + 5. * s;
            self.build_chrome_item(
                ChromeLineSpec {
                    text: &text,
                    color,
                    left: spec.left + status_inset,
                    max_w: spec.max_w - status_inset,
                    ..spec
                },
                false,
            )
        });
        [label, detail]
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
                WidgetFooterCellKind::Status(level)
                    if row.status == WidgetStatusPresentation::Text =>
                {
                    status_color(level, theme, theme.text_primary)
                }
                WidgetFooterCellKind::Status(_)
                | WidgetFooterCellKind::Counter
                | WidgetFooterCellKind::Progress { .. } => theme.text_muted,
                _ => theme.text_primary,
            };
            let formatted;
            let text = if let Some(icon) = &cell.icon {
                formatted = format!("{icon} {}", cell.text);
                &formatted
            } else if matches!(
                cell.kind,
                WidgetFooterCellKind::Counter | WidgetFooterCellKind::Progress { value: None, .. }
            ) && let Some(label) = cell.text.strip_suffix(": Unavailable")
            {
                formatted = format!("{label}: —");
                &formatted
            } else {
                &cell.text
            };
            let spec = ChromeLineSpec {
                text,
                bounds,
                left: bounds.x + leading,
                top: bounds.y + (bounds.height - CHROME_LINE_HEIGHT_LOGICAL * scale) * 0.5
                    - if progress { 1.5 * scale } else { 0. },
                max_w: bounds.width - leading - trailing,
                font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL,
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
                color,
                bold: false,
            };
            if button {
                self.push_chrome_button(spec);
            } else {
                self.push_chrome_line(spec);
            }
        }
    }
}
