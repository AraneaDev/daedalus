use daedalus_proto::workbench::WidgetDefinition;
use serde::de::DeserializeOwned;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AdvancedField {
    Id,
    PrimaryAction,
    Sources,
    Summary,
    Details,
    Rules,
    Actions,
}

impl AdvancedField {
    pub(crate) const JSON_ARRAYS: [Self; 5] = [
        Self::Sources,
        Self::Summary,
        Self::Details,
        Self::Rules,
        Self::Actions,
    ];

    pub(crate) fn is_json(self) -> bool {
        !matches!(self, Self::Id | Self::PrimaryAction)
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Id => "Widget ID",
            Self::PrimaryAction => "Primary action ID",
            Self::Sources => "Sources (JSON)",
            Self::Summary => "Summary fields (JSON)",
            Self::Details => "Detail fields (JSON)",
            Self::Rules => "Rules (JSON)",
            Self::Actions => "Actions (JSON)",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AdvancedFields {
    values: [String; 7],
}

pub(crate) type AdvancedFieldError = (AdvancedField, String);

impl AdvancedFields {
    pub(crate) fn new(id: &str, definition: &WidgetDefinition) -> Result<Self, serde_json::Error> {
        Ok(Self {
            values: [
                id.into(),
                definition
                    .display
                    .primary_action
                    .clone()
                    .unwrap_or_default(),
                serde_json::to_string_pretty(&definition.sources)?,
                serde_json::to_string_pretty(&definition.display.summary)?,
                serde_json::to_string_pretty(&definition.display.details)?,
                serde_json::to_string_pretty(&definition.rules)?,
                serde_json::to_string_pretty(&definition.actions)?,
            ],
        })
    }

    pub(crate) fn value(&self, field: AdvancedField) -> &str {
        &self.values[field as usize]
    }

    pub(crate) fn value_mut(&mut self, field: AdvancedField) -> &mut String {
        &mut self.values[field as usize]
    }

    pub(super) fn widget_id(&self) -> Result<&str, AdvancedFieldError> {
        let id = self.value(AdvancedField::Id).trim();
        if id.is_empty() {
            return Err((AdvancedField::Id, "Enter a widget ID.".into()));
        }
        Ok(id)
    }

    pub(super) fn definition(
        &self,
        mut definition: WidgetDefinition,
    ) -> Result<WidgetDefinition, AdvancedFieldError> {
        use AdvancedField::*;
        definition.sources = self.array(Sources)?;
        definition.display.summary = self.array(Summary)?;
        definition.display.details = self.array(Details)?;
        definition.rules = self.array(Rules)?;
        definition.actions = self.array(Actions)?;
        let primary = self.value(PrimaryAction).trim();
        definition.display.primary_action = (!primary.is_empty()).then(|| primary.to_owned());
        Ok(definition)
    }

    fn array<T: DeserializeOwned>(
        &self,
        field: AdvancedField,
    ) -> Result<Vec<T>, AdvancedFieldError> {
        serde_json::from_str(self.value(field))
            .map_err(|error| (field, format!("{}: {error}", field.label())))
    }
}
