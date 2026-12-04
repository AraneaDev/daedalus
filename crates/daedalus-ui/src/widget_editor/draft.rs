use super::advanced::{AdvancedFieldError, AdvancedFields};
use super::elements::ElementDraft;
use super::fields::{edit_fields, format_fields};
use daedalus_proto::workbench::{
    CommandOutput, MAX_WIDGET_WIDTH, MIN_WIDGET_WIDTH, NamedAction, NamedSource, RefreshPolicy,
    WidgetAction, WidgetAppearance, WidgetDefinition, WidgetInstance, WidgetSource, WidgetTemplate,
    WorkspaceCommand, WorkspaceDocument,
};

pub(crate) enum AppearanceInputError {
    Accent,
    Width,
}

#[derive(Clone, Debug)]
pub(super) enum TemplateChoice {
    Blank,
    Selected(Box<WidgetTemplate>),
}

impl std::fmt::Display for AppearanceInputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Accent => {
                f.write_str("Use #RRGGBB for Accent, or clear it to use the theme color.")
            }
            Self::Width => write!(
                f,
                "Enter a whole width from {MIN_WIDGET_WIDTH}–{MAX_WIDGET_WIDTH} px, or clear it for automatic sizing."
            ),
        }
    }
}

#[derive(Clone, Debug)]
pub struct WidgetDraft {
    pub(super) pending_save: Option<PendingWidgetSave>,
    exit_baseline: Option<DraftExitBaseline>,
    pub(crate) newer_edits_retained: bool,
    pub(super) revision: u64,
    pub existing: bool,
    pub widget: WidgetInstance,
    pub template: Option<WidgetTemplate>,
    pub(super) template_choice: Option<TemplateChoice>,
    pub definition: WidgetDefinition,
    pub executable: String,
    pub arguments: String,
    pub interval: String,
    pub output: CommandOutput,
    pub publish_key: String,
    pub published_source: bool,
    pub(crate) show_field_selectors: bool,
    pub(crate) preview_only: bool,
    pub summary: String,
    pub details: String,
    pub url: String,
    pub change_source: bool,
    pub(crate) accent: String,
    pub(crate) width: String,
    pub(crate) icon: String,
    pub(crate) editing_appearance: bool,
    pub(crate) advanced_fields: Option<AdvancedFields>,
    pub(crate) elements: Vec<ElementDraft>,
    pub(crate) editing_element: Option<usize>,
    pub(super) last_element: usize,
    pub(crate) element_target: Option<usize>,
    pub(crate) show_all_elements: bool,
    new_url_action_id: String,
}

#[derive(Clone, Debug)]
pub(super) struct PendingWidgetSave {
    pub(super) token: uuid::Uuid,
    pub(super) widget: WidgetInstance,
    pub(super) definition: Option<WidgetDefinition>,
    pub(super) exit_baseline: DraftExitBaseline,
}

#[derive(Clone, Debug)]
pub(crate) struct DraftExitBaseline {
    widget: WidgetInstance,
    text: Vec<String>,
    output: CommandOutput,
    template_applied: bool,
    pub(crate) advanced: Option<AdvancedFields>,
}

impl WidgetDraft {
    pub(super) fn new(
        revision: u64,
        widget: WidgetInstance,
        definition: WidgetDefinition,
        existing: bool,
    ) -> Self {
        let mut draft = Self {
            pending_save: None,
            exit_baseline: None,
            newer_edits_retained: false,
            revision,
            existing,
            widget,
            template: None,
            template_choice: None,
            definition,
            executable: String::new(),
            arguments: String::new(),
            interval: String::new(),
            output: CommandOutput::default(),
            publish_key: String::new(),
            published_source: false,
            show_field_selectors: false,
            preview_only: false,
            summary: String::new(),
            details: String::new(),
            url: String::new(),
            change_source: false,
            accent: String::new(),
            width: String::new(),
            icon: String::new(),
            editing_appearance: false,
            advanced_fields: None,
            elements: Vec::new(),
            editing_element: None,
            last_element: 0,
            element_target: None,
            show_all_elements: false,
            new_url_action_id: uuid::Uuid::new_v4().to_string(),
        };
        draft.load_fields();
        draft.exit_baseline = Some(draft.exit_baseline());
        draft
    }

    pub(crate) fn exit_baseline(&self) -> DraftExitBaseline {
        DraftExitBaseline {
            widget: self.exit_widget(),
            text: self.exit_text().map(str::to_owned).collect(),
            output: self.output.clone(),
            template_applied: self.template.is_some(),
            advanced: self.advanced_fields.clone(),
        }
    }

    pub(crate) fn accept_exit_baseline(&mut self, baseline: DraftExitBaseline) {
        self.exit_baseline = Some(baseline);
    }

    pub(crate) fn invalidate_exit_baseline(&mut self) {
        self.exit_baseline = None;
    }

    pub(crate) fn has_unsaved_edits(&self) -> bool {
        self.exit_baseline.as_ref().is_none_or(|baseline| {
            if self.exit_widget() != baseline.widget
                || (self.widget.definition.is_some()
                    && self.template.is_some() != baseline.template_applied)
            {
                return true;
            }
            if let Some(fields) = &self.advanced_fields {
                // Quick fields can still reflect the definition from before
                // the latest Advanced edit. Compare only the active values.
                baseline.advanced.as_ref() != Some(fields)
                    && baseline
                        .widget
                        .definition
                        .as_ref()
                        .and_then(|definition| {
                            AdvancedFields::new(&baseline.widget.id, definition).ok()
                        })
                        .as_ref()
                        != Some(fields)
            } else {
                self.output != baseline.output
                    || self
                        .exit_text()
                        .ne(baseline.text.iter().map(String::as_str))
            }
        })
    }

    fn exit_widget(&self) -> WidgetInstance {
        // A new draft with an empty name can still be clean. Keep the form text
        // separately so draft validation and normalization cannot mask edits.
        let mut widget = self.widget.clone();
        widget.definition = self.build_definition().ok();
        widget
    }

    fn exit_text(&self) -> impl Iterator<Item = &str> {
        [
            &self.executable,
            &self.arguments,
            &self.interval,
            &self.publish_key,
            &self.summary,
            &self.details,
            &self.url,
            &self.accent,
            &self.width,
            &self.icon,
        ]
        .into_iter()
        .chain(
            self.elements
                .iter()
                .flat_map(|element| [&element.maximum, &element.caption]),
        )
        .map(String::as_str)
    }

    pub fn set_template(&mut self, template: &WidgetTemplate) {
        self.template = Some(template.clone());
        self.widget.template = Some(template.id.clone());
        self.widget.name.clone_from(&template.name);
        self.definition.clone_from(&template.definition);
        self.change_source = false;
        self.load_fields();
    }

    pub fn replace_definition(&mut self, definition: WidgetDefinition) {
        self.definition = definition;
        self.change_source = false;
        self.load_fields();
    }

    pub(crate) fn commit_advanced_fields(&mut self) -> Result<(), AdvancedFieldError> {
        if let Some(fields) = &self.advanced_fields {
            let definition = fields.definition(self.definition.clone())?;
            if !self.existing {
                self.widget.id = fields.widget_id()?.into();
            }
            if definition != self.definition {
                self.replace_definition(definition);
            }
        }
        Ok(())
    }

    pub(crate) fn open_advanced_fields(&mut self) -> Result<(), String> {
        if self.advanced_fields.is_none() {
            let definition = self.build_definition()?;
            self.advanced_fields = Some(
                AdvancedFields::new(&self.widget.id, &definition)
                    .map_err(|error| error.to_string())?,
            );
            self.replace_definition(definition);
        }
        Ok(())
    }

    pub(crate) fn widget_id_editable(&self) -> bool {
        !self.existing && self.pending_save.is_none()
    }

    pub(crate) fn advanced_text_changed(&self, submitted: Option<&AdvancedFields>) -> bool {
        let Some(current) = &self.advanced_fields else {
            return false;
        };
        if let Some(submitted) = submitted {
            return current != submitted;
        }
        AdvancedFields::new(&self.widget.id, &self.definition)
            .is_ok_and(|initial| current != &initial)
    }

    pub(crate) fn simple_source(&self) -> bool {
        matches!(
            self.definition.sources.as_slice(),
            [] | [NamedSource {
                source: WidgetSource::Command { .. } | WidgetSource::Published { .. },
                ..
            }]
        )
    }

    fn load_fields(&mut self) {
        self.executable.clear();
        self.arguments.clear();
        self.interval.clear();
        self.publish_key.clear();
        self.published_source = false;
        self.output = CommandOutput::default();
        if let Some(source) = self.definition.sources.first() {
            match &source.source {
                WidgetSource::Command {
                    command,
                    refresh,
                    output,
                } => {
                    self.executable = command.argv.first().cloned().unwrap_or_default();
                    self.arguments =
                        serde_json::to_string(command.argv.get(1..).unwrap_or_default())
                            .unwrap_or_default();
                    self.interval = refresh
                        .interval_seconds
                        .map(|interval| interval.to_string())
                        .unwrap_or_default();
                    self.output.clone_from(output);
                }
                WidgetSource::Published { key } => {
                    self.publish_key.clone_from(key);
                    self.published_source = true;
                }
                _ => {}
            }
        }
        self.summary = format_fields(&self.definition.display.summary);
        self.details = format_fields(&self.definition.display.details);
        let display = &self.definition.display;
        self.accent = display.appearance.accent.clone().unwrap_or_default();
        self.width = display
            .appearance
            .width
            .map(|width| width.to_string())
            .unwrap_or_default();
        self.icon = display.icon.clone().unwrap_or_default();
        self.editing_appearance = false;
        self.elements = self
            .definition
            .display
            .elements
            .iter()
            .cloned()
            .map(ElementDraft::new)
            .collect();
        self.editing_element = None;
        self.last_element = 0;
        self.element_target = None;
        self.show_all_elements = self.elements.len() > 1;
        self.url =
            first_url(&self.definition.actions).map_or_else(String::new, |(_, url)| url.into());
    }

    pub fn build(&self) -> Result<WidgetInstance, String> {
        let mut widget = self.widget.clone();
        if let Some(fields) = &self.advanced_fields
            && !self.existing
        {
            widget.id = fields.widget_id().map_err(|(_, message)| message)?.into();
        }
        widget.name = widget.name.trim().into();
        if widget.name.is_empty() {
            return Err("Enter a name for the widget.".into());
        }
        widget.definition = Some(self.build_definition()?);
        Ok(widget)
    }

    pub(crate) fn build_definition(&self) -> Result<WidgetDefinition, String> {
        if let Some(fields) = &self.advanced_fields {
            return fields
                .definition(self.definition.clone())
                .map_err(|(_, message)| message);
        }
        let mut definition = self.definition.clone();
        self.update_source(&mut definition)?;
        self.update_display(&mut definition)?;
        definition.actions = self.available_actions();
        if let Some(id) = definition.display.primary_action.as_deref()
            && (id == self.new_url_action_id || self.definition.primary_action().is_some())
            && definition.primary_action().is_none()
        {
            definition.display.primary_action = None;
        }
        Ok(definition)
    }

    pub(crate) fn available_actions(&self) -> Vec<NamedAction> {
        let mut actions = self.definition.actions.clone();
        self.update_url(&mut actions);
        actions
    }

    pub(crate) fn primary_action_label(&self) -> Option<String> {
        let id = self.definition.display.primary_action.as_deref()?;
        self.available_actions()
            .into_iter()
            .find(|action| action.id == id)
            .map(|action| action.label)
    }

    pub(super) fn build_for_document(
        &self,
        document: &WorkspaceDocument,
    ) -> Result<WidgetInstance, String> {
        let mut widget = self.build()?;
        // Existing inline definitions stay explicit unless the user chooses a template.
        if (self.widget.definition.is_none() || self.template.is_some())
            && let Some(id) = widget.template.as_deref()
            && let Some(template) = document
                .templates
                .iter()
                .find(|candidate| candidate.id == id)
                .or(self.template.as_ref())
            && widget.definition.as_ref() == Some(&template.definition)
        {
            widget.definition = None;
        }
        Ok(widget)
    }

    fn update_source(&self, definition: &mut WidgetDefinition) -> Result<(), String> {
        if !self.change_source {
            return Ok(());
        }
        let source_id = definition
            .sources
            .first()
            .map_or("main", |source| source.id.as_str())
            .to_owned();
        let source = if self.published_source {
            let key = self.publish_key.trim();
            (!key.is_empty()).then(|| WidgetSource::Published { key: key.into() })
        } else if !self.executable.trim().is_empty() {
            let mut argv = vec![self.executable.trim().to_owned()];
            if !self.arguments.trim().is_empty() {
                let arguments: Vec<String> = serde_json::from_str(&self.arguments).map_err(
                    |_| "Arguments use a JSON array, for example [\"test\", \"--workspace\"].",
                )?;
                argv.extend(arguments);
            }
            let interval = if self.interval.trim().is_empty() {
                None
            } else {
                Some(
                    self.interval
                        .trim()
                        .parse::<u32>()
                        .ok()
                        .filter(|value| *value > 0)
                        .ok_or("Use a positive refresh interval in seconds.")?,
                )
            };
            let (env, timeout_seconds, on_runner_completion) =
                match definition.sources.first().map(|source| &source.source) {
                    Some(WidgetSource::Command {
                        command, refresh, ..
                    }) => (
                        command.env.clone(),
                        command.timeout_seconds,
                        refresh.on_runner_completion,
                    ),
                    _ => (Vec::new(), None, false),
                };
            Some(WidgetSource::Command {
                command: WorkspaceCommand {
                    argv,
                    env,
                    timeout_seconds,
                },
                refresh: RefreshPolicy {
                    interval_seconds: interval,
                    on_runner_completion,
                },
                output: self.output.clone(),
            })
        } else {
            if !self.arguments.trim().is_empty()
                || !self.interval.trim().is_empty()
                || self.output != CommandOutput::default()
            {
                return Err("Enter an executable for the command settings.".into());
            }
            None
        };
        if let Some(source) = source {
            let named = NamedSource {
                id: source_id,
                source,
            };
            if let Some(first) = definition.sources.first_mut() {
                *first = named;
            } else {
                definition.sources.push(named);
            }
        } else if matches!(
            definition.sources.first().map(|source| &source.source),
            Some(WidgetSource::Command { .. } | WidgetSource::Published { .. })
        ) {
            definition.sources.remove(0);
        }
        Ok(())
    }

    fn update_display(&self, definition: &mut WidgetDefinition) -> Result<(), String> {
        definition.display.appearance = self
            .validated_appearance()
            .map_err(|error| error.to_string())?;
        if self.icon != definition.display.icon.as_deref().unwrap_or_default() {
            let icon = self.icon.trim();
            definition.display.icon = (!icon.is_empty()).then(|| icon.into());
        }
        definition.display.summary = edit_fields(&self.summary, &definition.display.summary)?;
        definition.display.details = edit_fields(&self.details, &definition.display.details)?;
        definition.display.elements = self
            .elements
            .iter()
            .map(ElementDraft::build)
            .collect::<Result<_, _>>()?;
        Ok(())
    }

    pub(crate) fn validated_appearance(&self) -> Result<WidgetAppearance, AppearanceInputError> {
        let accent = self.accent.trim();
        let mut appearance = WidgetAppearance {
            accent: (!accent.is_empty()).then(|| accent.into()),
            ..self.definition.display.appearance.clone()
        };
        if appearance.accent.is_some() && appearance.accent_rgb().is_none() {
            return Err(AppearanceInputError::Accent);
        }
        let width = self.width.trim();
        appearance.width = if width.is_empty() {
            None
        } else {
            Some(
                width
                    .parse::<u16>()
                    .ok()
                    .filter(|width| (MIN_WIDGET_WIDTH..=MAX_WIDGET_WIDTH).contains(width))
                    .ok_or(AppearanceInputError::Width)?,
            )
        };
        Ok(appearance)
    }

    fn update_url(&self, actions: &mut Vec<NamedAction>) {
        let previous = first_url(actions);
        if self.url == previous.map_or("", |(_, url)| url) {
            return;
        }
        let url = self.url.trim();
        match (previous.map(|(index, _)| index), url.is_empty()) {
            (Some(index), true) => {
                actions.remove(index);
            }
            (Some(index), false) => {
                actions[index].action = WidgetAction::OpenUrl { url: url.into() }
            }
            (None, false) => actions.push(NamedAction {
                id: self.new_url_action_id.clone(),
                label: "Open link".into(),
                action: WidgetAction::OpenUrl { url: url.into() },
            }),
            (None, true) => {}
        }
    }
}

fn first_url(actions: &[NamedAction]) -> Option<(usize, &str)> {
    actions
        .iter()
        .enumerate()
        .find_map(|(index, action)| match &action.action {
            WidgetAction::OpenUrl { url } => Some((index, url.as_str())),
            _ => None,
        })
}
