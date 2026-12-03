use super::WidgetDraft;
use daedalus_proto::workbench::{WidgetElement, WidgetField};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WidgetElementKind {
    Label,
    Status,
    Counter,
    Progress,
    Button,
}

impl WidgetElementKind {
    pub(crate) const ALL: [Self; 5] = [
        Self::Label,
        Self::Status,
        Self::Counter,
        Self::Progress,
        Self::Button,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Label => "Label",
            Self::Status => "Status",
            Self::Counter => "Counter",
            Self::Progress => "Progress",
            Self::Button => "Button",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ElementDraft {
    pub element: WidgetElement,
    pub maximum: String,
    pub caption: String,
}

impl ElementDraft {
    pub fn new(element: WidgetElement) -> Self {
        let maximum = match &element {
            WidgetElement::Progress { max, .. } => max.to_string(),
            _ => String::new(),
        };
        let caption = element
            .value_field()
            .and_then(|field| field.label.clone())
            .unwrap_or_default();
        Self {
            element,
            maximum,
            caption,
        }
    }

    pub fn kind(&self) -> &'static str {
        self.element_kind().label()
    }

    pub fn element_kind(&self) -> WidgetElementKind {
        match self.element {
            WidgetElement::Label { .. } => WidgetElementKind::Label,
            WidgetElement::Status => WidgetElementKind::Status,
            WidgetElement::Counter { .. } => WidgetElementKind::Counter,
            WidgetElement::Progress { .. } => WidgetElementKind::Progress,
            WidgetElement::Button { .. } => WidgetElementKind::Button,
        }
    }

    pub fn change_kind(&mut self, kind: WidgetElementKind) -> bool {
        if self.element_kind() == kind {
            return false;
        }
        let value_field = || {
            self.element
                .value_field()
                .cloned()
                .unwrap_or_else(|| WidgetField {
                    source: String::new(),
                    field: String::new(),
                    label: None,
                })
        };
        let element = match kind {
            WidgetElementKind::Label => WidgetElement::Label {
                text: String::new(),
            },
            WidgetElementKind::Status => WidgetElement::Status,
            WidgetElementKind::Counter => WidgetElement::Counter {
                field: value_field(),
            },
            WidgetElementKind::Progress => WidgetElement::Progress {
                field: value_field(),
                max: 100,
            },
            WidgetElementKind::Button => WidgetElement::Button {
                action: String::new(),
            },
        };
        let mut next = Self::new(element);
        if next.element.value_field().is_some() && self.element.value_field().is_some() {
            next.caption = std::mem::take(&mut self.caption);
        }
        *self = next;
        true
    }

    pub fn build(&self) -> Result<WidgetElement, String> {
        let mut element = self.element.clone();
        if let Some(field) = value_field_mut(&mut element)
            && field.label.as_deref().unwrap_or_default() != self.caption
        {
            field.label = (!self.caption.is_empty()).then(|| self.caption.clone());
        }
        if let WidgetElement::Progress { max, .. } = &mut element {
            *max = self.progress_maximum()?;
        }
        Ok(element)
    }

    pub fn progress_maximum(&self) -> Result<u64, String> {
        self.maximum
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|value| (1..=i64::MAX as u64).contains(value))
            .ok_or_else(|| format!("Enter a progress maximum between 1 and {}.", i64::MAX))
    }

    pub fn value_field_mut(&mut self) -> Option<&mut WidgetField> {
        value_field_mut(&mut self.element)
    }
}

fn value_field_mut(element: &mut WidgetElement) -> Option<&mut WidgetField> {
    match element {
        WidgetElement::Counter { field } | WidgetElement::Progress { field, .. } => Some(field),
        _ => None,
    }
}

impl WidgetDraft {
    pub(crate) fn set_elements_active(&mut self, active: bool) {
        if active {
            self.editing_element = Some(self.last_element);
        } else if let Some(index) = self.editing_element.take() {
            self.last_element = index;
        }
    }

    pub(crate) fn selected_element(&self) -> Option<&ElementDraft> {
        self.elements.get(self.editing_element?)
    }

    pub(crate) fn add_element(&mut self, element: WidgetElement) {
        self.editing_element = Some(self.elements.len());
        self.elements.push(ElementDraft::new(element));
    }
}
