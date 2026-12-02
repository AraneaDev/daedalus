use super::{AppState, Rgba, Theme, quads::QuadInstance};
use crate::layout::Rect;
use crate::layout::footer::{
    STATUS_DOT_SIZE_LOGICAL, WidgetFooterCellKind, WidgetFooterRow, widget_text_inset,
};
use daedalus_proto::StatusLevel;
use daedalus_proto::workbench::{
    NamedAction, WidgetDefinition, WidgetDisplay, WidgetElement, WidgetResult,
    WidgetStatusPresentation, WidgetStyle, WidgetSurface,
};

pub(super) struct FooterWidget<'a> {
    name: &'a str,
    display: Option<&'a WidgetDisplay>,
    action: Option<&'a NamedAction>,
    result: Option<&'a WidgetResult>,
    action_pending: bool,
}

impl<'a> FooterWidget<'a> {
    pub(super) fn get(state: &'a AppState, index: Option<usize>) -> Option<Self> {
        let document = &state.workbench.as_ref()?.1.document;
        let widget = document.widgets.get(index?)?;
        let definition = document.widget_definition(widget);
        let result = state
            .widget_results
            .iter()
            .find(|report| report.id == widget.id)
            .map(|report| &report.result);
        let mut footer = Self::from_definition(&widget.name, definition, result);
        footer.action_pending = footer.action.is_some() && state.widget_actions_pending();
        Some(footer)
    }

    pub(super) fn from_definition(
        name: &'a str,
        definition: Option<&'a WidgetDefinition>,
        result: Option<&'a WidgetResult>,
    ) -> Self {
        Self {
            name,
            display: definition.map(|definition| &definition.display),
            action: definition
                .filter(|definition| definition.display.elements.is_empty())
                .and_then(WidgetDefinition::primary_action),
            result,
            action_pending: false,
        }
    }

    pub(super) fn appearance_sample(
        name: &'a str,
        display: &'a WidgetDisplay,
        result: &'a WidgetResult,
    ) -> Self {
        Self {
            name,
            display: Some(display),
            action: None,
            result: Some(result),
            action_pending: false,
        }
    }

    pub(super) fn style(&self) -> WidgetStyle {
        self.display
            .filter(|display| display.elements.is_empty())
            .map_or(WidgetStyle::default(), |display| display.style)
    }

    pub(super) fn title(&self) -> String {
        let label = self
            .action
            .map_or(self.name, |action| action.label.as_str());
        self.display
            .and_then(|display| display.icon.as_deref())
            .map_or_else(|| label.to_owned(), |icon| format!("{icon} {label}"))
    }

    pub(super) fn text_color(&self, theme: &Theme) -> Rgba {
        if self.action_pending {
            theme.text_muted
        } else if self.style() == WidgetStyle::Button {
            theme.border_focused
        } else {
            theme.text_primary
        }
    }

    pub(super) fn visible_status(&self, theme: &Theme) -> Option<(&WidgetResult, Rgba)> {
        let result = self.display_status()?;
        let color = match self.status_presentation() {
            WidgetStatusPresentation::Light => return None,
            WidgetStatusPresentation::Text => self.status_color(theme, theme.text_primary),
            WidgetStatusPresentation::LightAndText => theme.text_muted,
        };
        Some((result, color))
    }

    fn display_status(&self) -> Option<&WidgetResult> {
        self.result.filter(|result| {
            self.display.is_none_or(|display| {
                display.elements.is_empty()
                    || display
                        .elements
                        .iter()
                        .any(|element| matches!(element, WidgetElement::Status))
            }) && (self.status_presentation() == WidgetStatusPresentation::Light
                || result.level != StatusLevel::Info
                || result.label != self.name
                || !result.details.is_empty())
        })
    }

    fn status_color(&self, theme: &Theme, neutral: Rgba) -> Rgba {
        status_color(self.result.map(|result| result.level), theme, neutral)
    }

    pub(super) fn text_inset(&self) -> f32 {
        widget_text_inset(
            self.display
                .map_or(Default::default(), |display| display.appearance.density),
        )
    }

    pub(super) fn status_presentation(&self) -> WidgetStatusPresentation {
        self.display
            .map_or(Default::default(), |display| display.appearance.status)
    }

    pub(super) fn shows_status_light(&self) -> bool {
        self.status_presentation() != WidgetStatusPresentation::Text
            && self.display_status().is_some()
    }

    pub(super) fn paint(
        &self,
        quads: &mut Vec<QuadInstance>,
        bounds: Rect,
        row: Option<&WidgetFooterRow>,
        theme: &Theme,
        scale: f32,
    ) {
        self.paint_rows(
            quads,
            bounds,
            row.map(std::slice::from_ref).unwrap_or_default(),
            theme,
            scale,
        );
    }

    pub(super) fn paint_rows(
        &self,
        quads: &mut Vec<QuadInstance>,
        bounds: Rect,
        rows: &[WidgetFooterRow],
        theme: &Theme,
        scale: f32,
    ) {
        let (surface, custom_accent) =
            self.display
                .map_or((WidgetSurface::Automatic, None), |display| {
                    let appearance = &display.appearance;
                    let accent = appearance
                        .accent_rgb()
                        .map(|[r, g, b]| Rgba::from_rgb_u8(r, g, b));
                    (appearance.surface, accent)
                });
        let accent = custom_accent.unwrap_or(theme.border_focused);
        let radius = 5. * scale;
        match surface {
            WidgetSurface::Outline => {
                quads.push(QuadInstance::new(bounds, accent).rounded(radius, scale, 0.));
            }
            WidgetSurface::Automatic if self.style() == WidgetStyle::Button => {
                quads.push(
                    QuadInstance::new(bounds, accent.with_alpha(0.035)).rounded(radius, 0., 0.),
                );
            }
            WidgetSurface::Flat | WidgetSurface::Automatic => {}
        }
        for row in rows {
            paint_cells(quads, row, theme, accent, scale);
        }
        if rows.is_empty() && self.shows_status_light() {
            paint_status_light(
                quads,
                bounds,
                self.text_inset() * scale,
                self.status_color(theme, theme.text_muted),
                scale,
            );
        }
    }
}

pub(super) fn status_color(level: Option<StatusLevel>, theme: &Theme, neutral: Rgba) -> Rgba {
    match level {
        Some(StatusLevel::Ok) => theme.status_ok,
        Some(StatusLevel::Warn) => theme.status_busy,
        Some(StatusLevel::Error) => theme.status_err,
        _ => neutral,
    }
}

fn paint_cells(
    quads: &mut Vec<QuadInstance>,
    row: &WidgetFooterRow,
    theme: &Theme,
    accent: Rgba,
    scale: f32,
) {
    let inset = row.text_inset * scale;
    for cell in &row.cells {
        let bounds = cell.bounds;
        match cell.kind {
            WidgetFooterCellKind::Button => {
                let control = Rect::new(
                    bounds.x,
                    bounds.y + 2. * scale,
                    bounds.width,
                    bounds.height - 4. * scale,
                );
                quads.push(
                    QuadInstance::new(control, accent.with_alpha(0.035)).rounded(
                        4. * scale,
                        0.,
                        0.,
                    ),
                );
            }
            WidgetFooterCellKind::Progress { value, max } => {
                let track = Rect::new(
                    bounds.x + inset,
                    bounds.bottom() - 5. * scale,
                    bounds.width - 2. * inset,
                    2. * scale,
                );
                let radius = track.height * 0.5;
                quads.push(
                    QuadInstance::new(track, theme.border_unfocused.with_alpha(0.72))
                        .rounded(radius, 0., 0.),
                );
                if let Some(value) = value.filter(|_| max > 0) {
                    let max = max as f64;
                    let width = track.width * (value.clamp(0., max) / max) as f32;
                    if width > 0. {
                        let filled = Rect { width, ..track };
                        quads.push(QuadInstance::new(filled, accent.with_alpha(0.62)).rounded(
                            radius.min(width * 0.5),
                            0.,
                            0.,
                        ));
                    }
                }
            }
            WidgetFooterCellKind::Status(level) if row.status != WidgetStatusPresentation::Text => {
                paint_status_light(
                    quads,
                    bounds,
                    inset,
                    status_color(level, theme, theme.text_muted),
                    scale,
                );
            }
            _ => {}
        }
    }
}

fn paint_status_light(
    quads: &mut Vec<QuadInstance>,
    bounds: Rect,
    inset: f32,
    color: Rgba,
    scale: f32,
) {
    let reserved = STATUS_DOT_SIZE_LOGICAL * scale;
    let size = 6. * scale;
    let dot = Rect::new(
        bounds.x + inset + (reserved - size) * 0.5,
        bounds.y + (bounds.height - size) * 0.5,
        size,
        size,
    );
    quads.push(QuadInstance::new(dot, color).rounded(size * 0.5, 0., 0.));
}
