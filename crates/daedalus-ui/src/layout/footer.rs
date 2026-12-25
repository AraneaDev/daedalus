use super::{Rect, WIDGET_BUTTON_GAP_LOGICAL, WIDGET_BUTTON_MIN_LOGICAL_WIDTH, WorkspaceLayout};
use daedalus_proto::StatusLevel;
use daedalus_proto::workbench::{
    NamedAction, WidgetDefinition, WidgetDensity, WidgetElement, WidgetInstance, WidgetResult,
    WidgetSnapshot, WidgetStatusPresentation, WorkspaceDocument,
};
use unicode_width::UnicodeWidthStr;

pub(crate) const STATUS_DOT_SIZE_LOGICAL: f32 = 8.;
const WIDGET_BUTTON_MAX_LOGICAL_WIDTH: f32 = 190.;
const DETAILS_WIDTH: f32 = 26.;
const CHROME_GLYPH_LOGICAL_WIDTH: f32 = 9.;
const UNAVAILABLE: &str = "Unavailable";

fn implicit_primary_action(definition: &WidgetDefinition) -> Option<&NamedAction> {
    let action = definition.primary_action()?;
    let elements = &definition.display.elements;
    (!elements.is_empty()
        && !elements
            .iter()
            .any(|element| element.action_id() == Some(action.id.as_str())))
    .then_some(action)
}

/// Resolves a footer button and the optional ID sent to default or named activation.
pub fn widget_footer_action(
    definition: &WidgetDefinition,
    element: Option<usize>,
) -> Option<(&NamedAction, Option<&str>)> {
    match element {
        Some(index) if index == definition.display.elements.len() => {
            implicit_primary_action(definition).map(|action| (action, None))
        }
        Some(index) => definition
            .element_action(index)
            .map(|action| (action, Some(action.id.as_str()))),
        None if definition.display.elements.is_empty() => {
            definition.primary_action().map(|action| (action, None))
        }
        None => None,
    }
}

pub(crate) fn widget_progress_reading(reading: &str, max: u64) -> Option<(&str, f64)> {
    let reading = reading.trim();
    let value = reading.parse::<f64>().ok()?;
    (value.is_finite() && max > 0).then_some((reading, value))
}

pub(crate) fn widget_text_inset(density: WidgetDensity) -> f32 {
    match density {
        WidgetDensity::Compact => 4.,
        WidgetDensity::Standard => 6.,
        WidgetDensity::Spacious => 9.,
    }
}

pub(crate) fn widget_status_text_inset(inset: f32) -> f32 {
    2. * inset + STATUS_DOT_SIZE_LOGICAL
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WidgetFooterCellKind {
    Text,
    Counter,
    Status(Option<StatusLevel>),
    Progress { value: Option<f64>, max: u64 },
    Button,
}

impl WidgetFooterCellKind {
    pub(crate) fn leading_text_inset(self, inset: f32, status: WidgetStatusPresentation) -> f32 {
        match (self, status) {
            (Self::Status(_), WidgetStatusPresentation::LightAndText) => {
                widget_status_text_inset(inset)
            }
            (Self::Status(_), WidgetStatusPresentation::Light) => inset + STATUS_DOT_SIZE_LOGICAL,
            _ => inset,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WidgetFooterCell {
    pub bounds: Rect,
    pub text: String,
    pub(crate) icon: Option<String>,
    pub(crate) value_start: Option<usize>,
    pub kind: WidgetFooterCellKind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WidgetFooterRow {
    pub widget: usize,
    pub cells: Vec<WidgetFooterCell>,
    pub(crate) text_inset: f32,
    pub(crate) status: WidgetStatusPresentation,
    leading_status: Option<usize>,
}

impl WidgetFooterRow {
    /// Returns cells in visual order with their stable storage indices.
    pub fn cells_in_reading_order(&self) -> impl Iterator<Item = (usize, &WidgetFooterCell)> {
        let (configured, implicit) = self
            .cells
            .split_at(self.leading_status.unwrap_or(self.cells.len()));
        implicit
            .iter()
            .enumerate()
            .map(|(index, cell)| (configured.len() + index, cell))
            .chain(configured.iter().enumerate())
    }
}

pub struct WidgetFooterPreview {
    pub bounds: Rect,
    pub rows: Vec<WidgetFooterRow>,
    pub standalone: Option<WidgetFooterCell>,
}

impl WidgetFooterPreview {
    pub(crate) fn build(
        name: &str,
        definition: &WidgetDefinition,
        result: &WidgetResult,
        available_width: f32,
        scale: f32,
    ) -> Option<Self> {
        if available_width <= 0. {
            return None;
        }
        if definition.display.elements.is_empty() {
            let width = definition
                .display
                .appearance
                .width
                .map_or(WIDGET_BUTTON_MAX_LOGICAL_WIDTH, f32::from)
                * scale;
            let bounds = Rect::new(0., 0., width.min(available_width), 24. * scale);
            let action = definition.primary_action();
            let title = action.filter(|action| action.label != name).map_or_else(
                || name.to_owned(),
                |action| format!("{name} · {}", action.label),
            );
            let text = if definition.display.appearance.status == WidgetStatusPresentation::Light
                || result.level != StatusLevel::Info
                || result.label != name
                || !result.details.is_empty()
            {
                format!("{title} · {}", result.status_text())
            } else {
                title
            };
            return Some(Self {
                bounds,
                rows: Vec::new(),
                standalone: Some(WidgetFooterCell {
                    bounds,
                    text,
                    icon: None,
                    value_start: None,
                    kind: action
                        .map_or(WidgetFooterCellKind::Text, |_| WidgetFooterCellKind::Button),
                }),
            });
        }
        let mut definition = definition.clone();
        let elements = &mut definition.display.elements;
        let prepend_name = !elements
            .iter()
            .any(|element| matches!(element, WidgetElement::Label { text } if text == name));
        if prepend_name {
            elements.insert(0, WidgetElement::Label { text: name.into() });
        }
        let mut content = RowContent::build(name, &definition, Some(result))?;
        content.expose_primary_action(f32::INFINITY, scale);
        let width = definition
            .display
            .appearance
            .width
            .map_or_else(|| content.width(scale), |width| f32::from(width) * scale)
            .min(available_width);
        let RowContent {
            mut cells,
            gutter,
            text_inset,
            status,
            implicit_status,
            ..
        } = content;
        if implicit_status {
            let status = cells.pop().expect("implicit status cell");
            cells.insert(usize::from(prepend_name), status);
        }
        let inset = 2. * gutter;
        let row_height = 24. * scale;
        let usable = (width / scale - inset).max(0.);
        let mut rows = Vec::new();
        let mut line = Vec::new();
        let mut used = 0.;
        let append = |cells, rows: &mut Vec<WidgetFooterRow>| {
            let y = rows.len() as f32 * row_height;
            rows.push(
                RowContent {
                    cells,
                    primary_action: None,
                    gutter,
                    text_inset,
                    status,
                    implicit_status: false,
                }
                .into_row(0, Rect::new(0., y, width, row_height), scale),
            );
        };
        for mut cell in cells {
            cell.min_logical_width = cell.min_logical_width.min(usable);
            if !line.is_empty() && used + gutter + cell.min_logical_width > usable {
                append(std::mem::take(&mut line), &mut rows);
                used = 0.;
            }
            if !line.is_empty() {
                used += gutter;
            }
            used += cell.min_logical_width;
            line.push(cell);
        }
        if !line.is_empty() {
            append(line, &mut rows);
        }
        Some(Self {
            bounds: Rect::new(0., 0., width, rows.len() as f32 * row_height),
            rows,
            standalone: None,
        })
    }

    pub(crate) fn place(&mut self, x: f32, y: f32) {
        self.bounds.x = x;
        self.bounds.y = y;
        if let Some(cell) = &mut self.standalone {
            cell.bounds = self.bounds;
        }
        for row in &mut self.rows {
            for cell in &mut row.cells {
                cell.bounds.x += x;
                cell.bounds.y += y;
            }
        }
    }
}

struct FooterSlot {
    widget: Option<usize>,
    width: f32,
    preferred_width: Option<f32>,
    row: Option<RowContent>,
    details: bool,
}

impl FooterSlot {
    fn flexible(&self) -> bool {
        self.preferred_width.is_none() && self.row.is_none()
    }
}

struct RowContent {
    cells: Vec<CellContent>,
    primary_action: Option<CellContent>,
    gutter: f32,
    text_inset: f32,
    status: WidgetStatusPresentation,
    implicit_status: bool,
}

impl RowContent {
    fn build(
        name: &str,
        definition: &WidgetDefinition,
        result: Option<&WidgetResult>,
    ) -> Option<Self> {
        let display = &definition.display;
        if display.elements.is_empty() {
            return None;
        }
        let density = display.appearance.density;
        let text_inset = widget_text_inset(density);
        let status = display.appearance.status;
        let gutter = match density {
            WidgetDensity::Compact => 2.,
            WidgetDensity::Standard => 3.,
            WidgetDensity::Spacious => 5.,
        };
        let title = display
            .elements
            .iter()
            .position(|element| matches!(element, WidgetElement::Label { text } if text == name));
        let mut cells: Vec<_> = display
            .elements
            .iter()
            .enumerate()
            .map(|(index, element)| {
                let mut cell =
                    CellContent::build(definition, result, index, element, text_inset, status);
                if title == Some(index)
                    && let Some(icon) = &display.icon
                {
                    cell.min_logical_width = cell.min_logical_width.max(
                        text_width(icon)
                            + text_width(" ")
                            + text_width(&cell.text)
                            + 2. * text_inset,
                    );
                    cell.icon = Some(icon.clone());
                }
                cell
            })
            .collect();
        let implicit_status = !display.elements.contains(&WidgetElement::Status);
        if implicit_status {
            // Keep the configured cells at their original indices for pointer and keyboard actions.
            cells.push(CellContent::build(
                definition,
                result,
                cells.len(),
                &WidgetElement::Status,
                text_inset,
                status,
            ));
        }
        Some(Self {
            cells,
            primary_action: implicit_primary_action(definition).map(|action| {
                CellContent::build(
                    definition,
                    result,
                    display.elements.len(),
                    &WidgetElement::Button {
                        action: action.id.clone(),
                    },
                    text_inset,
                    status,
                )
            }),
            gutter,
            text_inset,
            status,
            implicit_status,
        })
    }

    fn expose_primary_action(&mut self, spare: f32, scale: f32) -> f32 {
        let Some(cell) = self.primary_action.take() else {
            return 0.;
        };
        let extra = (cell.min_logical_width + self.gutter) * scale;
        if extra > spare {
            return 0.;
        }
        let index = self.cells.len() - usize::from(self.implicit_status);
        self.cells.insert(index, cell);
        extra
    }

    fn width(&self, scale: f32) -> f32 {
        let gutter = self.gutter * scale;
        self.cells
            .iter()
            .map(|cell| cell.min_logical_width * scale)
            .sum::<f32>()
            + 2. * gutter
            + (self.cells.len() as f32 - 1.) * gutter
    }

    fn into_row(self, widget: usize, bounds: Rect, scale: f32) -> WidgetFooterRow {
        let gutter = self.gutter * scale;
        let extra = (bounds.width - self.width(scale)).max(0.);
        let flexible = self
            .cells
            .iter()
            .rposition(|cell| matches!(cell.kind, WidgetFooterCellKind::Progress { .. }))
            .or_else(|| {
                self.cells.iter().position(|cell| {
                    self.status != WidgetStatusPresentation::Light
                        && matches!(cell.kind, WidgetFooterCellKind::Status(_))
                })
            });
        let width_of = |index, cell: &CellContent| {
            cell.min_logical_width * scale + if flexible == Some(index) { extra } else { 0. }
        };
        let row_left = bounds.x + gutter;
        let leading_status = self.implicit_status.then(|| self.cells.len() - 1);
        let mut configured_left = leading_status.map_or(row_left, |index| {
            row_left + width_of(index, &self.cells[index]) + gutter
        });
        let cells = self
            .cells
            .into_iter()
            .enumerate()
            .map(|(index, cell)| {
                let width = width_of(index, &cell);
                let left = if leading_status == Some(index) {
                    row_left
                } else {
                    let left = configured_left;
                    configured_left += width + gutter;
                    left
                };
                let bounds = Rect::new(left, bounds.y, width, bounds.height);
                WidgetFooterCell {
                    bounds,
                    text: cell.text,
                    icon: cell.icon,
                    value_start: cell.value_start,
                    kind: cell.kind,
                }
            })
            .collect();
        WidgetFooterRow {
            widget,
            cells,
            text_inset: self.text_inset,
            status: self.status,
            leading_status,
        }
    }
}

struct CellContent {
    text: String,
    icon: Option<String>,
    value_start: Option<usize>,
    kind: WidgetFooterCellKind,
    min_logical_width: f32,
}

impl CellContent {
    fn build(
        definition: &WidgetDefinition,
        result: Option<&WidgetResult>,
        index: usize,
        element: &WidgetElement,
        text_inset: f32,
        status: WidgetStatusPresentation,
    ) -> Self {
        use WidgetFooterCellKind as Kind;
        let mut value_start = None;
        let mut metric_text = |label: &str, value: &str| {
            let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
            value_start = Some(label.len() + ": ".len());
            format!("{label}: {value}")
        };
        // Only configured strings and fixed allowances determine the dimensions.
        // Refreshing a report must leave button hit targets in place.
        let (text, kind, reserved_text_width) = match element {
            WidgetElement::Label { text } => (text.clone(), Kind::Text, text_width(text)),
            WidgetElement::Status => {
                let level = result.map(|result| result.level);
                let text = result.map_or_else(|| "No status".to_owned(), WidgetResult::status_text);
                let width = if status == WidgetStatusPresentation::Light {
                    0.
                } else {
                    18. * CHROME_GLYPH_LOGICAL_WIDTH
                };
                (text, Kind::Status(level), width)
            }
            WidgetElement::Counter { field } => {
                let value = result
                    .and_then(|result| result.element_value(field))
                    .unwrap_or(UNAVAILABLE);
                let label = field.label.as_deref().unwrap_or(&field.field);
                (
                    metric_text(label, value),
                    Kind::Counter,
                    text_width(label) + text_width(": 00000"),
                )
            }
            WidgetElement::Progress { field, max } => {
                let reading = result
                    .and_then(|result| result.element_value(field))
                    .and_then(|reading| widget_progress_reading(reading, *max));
                let label = field.label.as_deref().unwrap_or(&field.field);
                let text = match reading {
                    Some((reading, _)) => metric_text(label, &format!("{reading}/{max}")),
                    None => metric_text(label, UNAVAILABLE),
                };
                let value_width = text_width(&format!(": {max}/{max}"));
                (
                    text,
                    Kind::Progress {
                        value: reading.map(|(_, value)| value),
                        max: *max,
                    },
                    text_width(label) + value_width.max(text_width(": —")),
                )
            }
            WidgetElement::Button { action } => {
                let (text, kind) = widget_footer_action(definition, Some(index))
                    .map_or((action.as_str(), Kind::Text), |(action, _)| {
                        (action.label.as_str(), Kind::Button)
                    });
                (text.to_owned(), kind, text_width(text))
            }
        };
        let minimum = match kind {
            Kind::Button => 46.,
            Kind::Progress { .. } => 66.,
            _ => 24.,
        };
        Self {
            text: text.split_whitespace().collect::<Vec<_>>().join(" "),
            icon: None,
            value_start,
            kind,
            min_logical_width: (reserved_text_width
                + kind.leading_text_inset(text_inset, status)
                + text_inset)
                .max(minimum),
        }
    }
}

fn text_width(text: &str) -> f32 {
    UnicodeWidthStr::width(text) as f32 * CHROME_GLYPH_LOGICAL_WIDTH
}

fn allocate_footer_slots(
    document: &WorkspaceDocument,
    reports: &[WidgetSnapshot],
    pinned: Vec<(usize, &WidgetInstance)>,
    room: f32,
    scale: f32,
) -> Vec<FooterSlot> {
    let gap = WIDGET_BUTTON_GAP_LOGICAL * scale;
    let minimum = WIDGET_BUTTON_MIN_LOGICAL_WIDTH * scale;
    let max = ((room + gap) / (minimum + gap)) as usize;
    if max == 0 || pinned.is_empty() {
        return Vec::new();
    }
    let overflow = pinned.len() > max;
    let visible = if overflow { max - 1 } else { pinned.len() };
    let count = visible + usize::from(overflow);
    let width_budget = room - (count as f32 - 1.) * gap;
    let mut spare = (width_budget - count as f32 * minimum).max(0.);
    let mut slots = Vec::with_capacity(count);

    // Reserve each compact slot and the minimum size for any composition that fits.
    for (index, widget) in pinned.into_iter().take(visible) {
        let mut slot = FooterSlot {
            widget: Some(index),
            width: minimum,
            preferred_width: None,
            row: None,
            details: false,
        };
        if let Some(definition) = document.widget_definition(widget) {
            slot.preferred_width = definition
                .display
                .appearance
                .width
                .map(|width| f32::from(width) * scale);
            let result = reports
                .iter()
                .find(|report| report.id == widget.id)
                .map(|report| &report.result);
            if let Some(row) = RowContent::build(&widget.name, definition, result) {
                let width = (row.width(scale) + DETAILS_WIDTH * scale).max(minimum);
                let extra = width - minimum;
                if extra <= spare {
                    spare -= extra;
                    slot.width = width;
                    slot.row = Some(row);
                    slot.details = true;
                }
            } else {
                slot.details = definition.primary_action().is_some()
                    && result.is_some_and(|result| !result.details.is_empty());
            }
        }
        slots.push(slot);
    }
    if overflow {
        slots.push(FooterSlot {
            widget: None,
            width: minimum,
            preferred_width: None,
            row: None,
            details: false,
        });
    }

    // Reserve room for configured cells before adding any implicit actions.
    for slot in &mut slots {
        if let Some(content) = &mut slot.row {
            let extra = content.expose_primary_action(spare, scale);
            slot.width += extra;
            spare -= extra;
        }
    }

    // Apply preferences only after the other slots and compositions have room.
    for slot in &mut slots {
        if let Some(preferred_width) = slot.preferred_width {
            let extra = (preferred_width - slot.width).clamp(0., spare);
            slot.width += extra;
            spare -= extra;
        }
    }
    let flexible_count = slots.iter().filter(|slot| slot.flexible()).count().max(1);
    let flexible_width =
        (minimum + spare / flexible_count as f32).min(WIDGET_BUTTON_MAX_LOGICAL_WIDTH * scale);
    for slot in slots.iter_mut().filter(|slot| slot.flexible()) {
        slot.width = flexible_width;
    }
    slots
}

impl WorkspaceLayout {
    pub fn widget_row(&self, index: Option<usize>) -> Option<&WidgetFooterRow> {
        let index = index?;
        self.widget_rows.iter().find(|row| row.widget == index)
    }

    pub fn widget_details_rect(&self, widget: usize) -> Option<Rect> {
        self.widget_details
            .iter()
            .find(|(index, _)| *index == widget)
            .map(|(_, rect)| *rect)
    }

    pub fn set_widget_footer(
        &mut self,
        bar: Rect,
        document: &WorkspaceDocument,
        reports: &[WidgetSnapshot],
        scale: f32,
    ) {
        self.widget_buttons.clear();
        self.widget_rows.clear();
        self.widget_details.clear();
        let pinned: Vec<_> = document
            .widgets
            .iter()
            .enumerate()
            .filter(|(_, widget)| widget.pinned)
            .collect();
        self.widget_bar = (!pinned.is_empty()).then_some(bar);
        let gap = WIDGET_BUTTON_GAP_LOGICAL * scale;
        let start = self
            .cargo_buttons(scale)
            .last()
            .map_or(bar.x + gap, |(_, rect)| rect.right() + gap);
        let room = (bar.right() - start - gap).max(0.);
        let slots = allocate_footer_slots(document, reports, pinned, room, scale);
        let mut x = start;
        for slot in slots {
            let bounds = Rect::new(x, bar.y + gap, slot.width, bar.height - gap * 2.);
            self.widget_buttons.push((slot.widget, bounds));
            if let Some(widget) = slot.widget {
                let mut content = bounds;
                if slot.details {
                    let width = DETAILS_WIDTH * scale;
                    content.width -= width;
                    self.widget_details.push((
                        widget,
                        Rect::new(content.right(), bounds.y, width, bounds.height),
                    ));
                }
                if let Some(row) = slot.row {
                    self.widget_rows.push(row.into_row(widget, content, scale));
                }
            }
            x += slot.width + gap;
        }
    }
}
