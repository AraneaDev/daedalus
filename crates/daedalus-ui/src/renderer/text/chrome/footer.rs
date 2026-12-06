use super::{
    AppState, CHROME_LINE_HEIGHT_LOGICAL, CHROME_SUB_FONT_SIZE_LOGICAL, ChromeLineSpec, ChromeText,
    Rect, TextRenderer, Theme, WorkbenchIcon, WorkspaceLayout,
};
use crate::layout::footer::{
    WidgetFooterCellKind, WidgetFooterRow, widget_status_text_inset, widget_text_inset,
};
use crate::renderer::footer_widget::{FooterWidget, status_color};
use crate::theme::Rgba;
use daedalus_proto::StatusLevel;
use daedalus_proto::workbench::{WidgetDensity, WidgetStatusPresentation};
use glyphon::cosmic_text::{FeatureTag, FontFeatures};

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
        for &(index, mut bounds) in &layout.widget_buttons {
            if let Some(details) = index.and_then(|widget| layout.widget_details_rect(widget)) {
                self.footer_icon(WorkbenchIcon::Output, details, theme.text_muted);
                bounds.width = details.x - bounds.x;
            } else if index.is_none() {
                let icon = Rect {
                    x: bounds.x + widget_text_inset(WidgetDensity::Standard) * s,
                    width: 14. * s,
                    ..bounds
                };
                self.footer_icon(WorkbenchIcon::Board, icon, theme.text_primary);
                let label_offset = icon.width + 7. * s;
                bounds.x += label_offset;
                bounds.width = (bounds.width - label_offset).max(0.);
            }
            if let Some(row) = layout.widget_row(index) {
                let items = self.widget_row_text(row, theme, s, state.widget_actions_pending());
                self.chrome_items.extend(items);
                continue;
            }
            let widget = FooterWidget::get(state, index);
            let items = self.standalone_widget_text(widget.as_ref(), bounds, theme, s);
            self.chrome_items.extend(items.into_iter().flatten());
        }
    }

    fn footer_icon(&mut self, icon: WorkbenchIcon, bounds: Rect, color: Rgba) {
        let size = (14. * self.scale_factor)
            .min(bounds.width)
            .min(bounds.height);
        self.workspace_glyph(
            icon,
            bounds.x + (bounds.width - size) / 2.,
            bounds.y + (bounds.height - size) / 2.,
            size,
            color,
        );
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
        let status = widget.and_then(|widget| widget.visible_status(theme));
        let gap = 5. * s;
        let priority = status.and_then(|(result, color)| {
            if !matches!(result.level, StatusLevel::Warn | StatusLevel::Error) {
                return None;
            }
            let heading = result.severity_label();
            let item = self.build_chrome_text(
                ChromeLineSpec {
                    text: heading,
                    color,
                    ..spec
                },
                ChromeText::START,
            )?;
            let width = item.buffer.layout_runs().next()?.line_w;
            (width + gap + 16. * s <= spec.max_w).then_some((heading, width))
        });
        let name_spec = priority.map_or(spec, |(_, width)| ChromeLineSpec {
            max_w: spec.max_w - width - gap - s,
            ..spec
        });
        let label = self.build_chrome_text(
            name_spec,
            ChromeText::line(widget.is_some() && status.is_none() && !light),
        );
        let detail = status.and_then(|(result, color)| {
            let width = label.as_ref()?.buffer.layout_runs().next()?.line_w;
            let status_inset = width + gap;
            let available = spec.max_w - status_inset;
            let full;
            let text = if let Some((heading, heading_width)) = priority
                && available < heading_width + 16. * s
            {
                heading
            } else {
                full = result.status_text();
                &full
            };
            self.build_chrome_text(
                ChromeLineSpec {
                    text,
                    color,
                    left: spec.left + status_inset,
                    max_w: available,
                    ..spec
                },
                ChromeText::START,
            )
        });
        [label, detail]
    }

    pub(in crate::renderer::text) fn widget_row_text(
        &mut self,
        row: &WidgetFooterRow,
        theme: &Theme,
        scale: f32,
        actions_pending: bool,
    ) -> Vec<crate::renderer::text::ChromeTextItem> {
        let trailing = row.text_inset * scale;
        let mut items = Vec::new();
        for (_, cell) in row.cells_in_reading_order() {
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
                WidgetFooterCellKind::Button if actions_pending => theme.text_muted,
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
                font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL * scale / self.scale_factor,
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL * scale / self.scale_factor,
                color,
                bold: false,
            };
            let item = if button {
                self.build_chrome_text(spec, ChromeText::CENTERED)
            } else if let Some(start) = cell.value_start
                && let Some((label, value)) = text.split_at_checked(start)
                && !value.is_empty()
            {
                self.build_chrome_text_with(
                    spec,
                    ChromeText::START,
                    glyphon::Family::SansSerif,
                    |buffer, attrs, shaping| {
                        let mut features = FontFeatures::new();
                        features.enable(FeatureTag::new(b"tnum"));
                        let reading = attrs
                            .clone()
                            .color(theme.text_primary.to_glyphon_color())
                            .font_features(features);
                        buffer.set_rich_text(
                            [(label, attrs.clone()), (value, reading)],
                            attrs,
                            shaping,
                            None,
                        );
                    },
                )
            } else {
                self.build_chrome_text(spec, ChromeText::START)
            };
            items.extend(item);
        }
        items
    }
}
