use super::{Control, SettingsAction, SettingsDialog};
use crate::settings::{AdvancedField, ElementCardControl, WidgetElementKind, WidgetOutputChoice};
use crate::widget_editor::{AdvancedFields, AppearanceInputError};
use Control::*;
use daedalus_proto::workbench::{
    WidgetDensity, WidgetStatusPresentation, WidgetStyle, WidgetSurface, WidgetTemplate,
};
use daedalus_proto::{ClientMessage, WorkspaceId};

impl SettingsDialog {
    pub(in crate::settings) fn widget_template_picker_available(&self) -> bool {
        self.template_edit.is_none()
            && self.widget_editor_page() == Some(CustomEditorDefinition)
            && self.template_library_current()
            && (self.custom.widget_template_options().next().is_some()
                || self.custom.selected_widget_template_id().is_some()
                || self
                    .custom
                    .draft
                    .as_ref()
                    .is_some_and(|draft| draft.widget.template.is_some()))
    }

    pub(super) fn definition_rows(&self, pages: Vec<Control>) -> Vec<Vec<Control>> {
        if let Some(draft) = &self.custom.draft
            && draft.editing_element.is_some()
        {
            return self.element_rows(pages, draft);
        }
        if self.custom.advanced {
            return vec![
                pages,
                vec![CustomDefinition],
                vec![
                    CustomDiscardDefinition,
                    CustomApplyDefinition,
                    CustomBack,
                    CustomPreview,
                    CustomSave,
                ],
            ];
        }
        if self
            .custom
            .draft
            .as_ref()
            .is_some_and(|draft| draft.advanced_fields.is_some())
        {
            let mut rows = vec![
                pages,
                vec![CustomOpenDefinition],
                vec![
                    CustomAdvancedField(AdvancedField::Id),
                    CustomAdvancedField(AdvancedField::PrimaryAction),
                ],
            ];
            rows.extend(AdvancedField::JSON_ARRAYS.map(|field| vec![CustomAdvancedField(field)]));
            rows.push(vec![CustomBack, CustomPreview, CustomSave]);
            return rows;
        }
        if self
            .custom
            .draft
            .as_ref()
            .is_some_and(|draft| draft.editing_appearance)
        {
            return vec![
                pages,
                vec![
                    StyleChoice(WidgetStyle::Badge),
                    StyleChoice(WidgetStyle::Button),
                    StyleChoice(WidgetStyle::Led),
                ],
                vec![
                    DensityChoice(WidgetDensity::Compact),
                    DensityChoice(WidgetDensity::Standard),
                    DensityChoice(WidgetDensity::Spacious),
                ],
                vec![
                    SurfaceChoice(WidgetSurface::Automatic),
                    SurfaceChoice(WidgetSurface::Flat),
                    SurfaceChoice(WidgetSurface::Outline),
                ],
                vec![
                    StatusChoice(WidgetStatusPresentation::LightAndText),
                    StatusChoice(WidgetStatusPresentation::Light),
                    StatusChoice(WidgetStatusPresentation::Text),
                ],
                vec![CustomAccent],
                vec![CustomIcon, CustomWidth],
                vec![CustomBack, CustomPreview, CustomSave],
            ];
        }
        let mut rows = vec![pages];
        if self.template_edit.is_none() {
            if self.picker_trigger() == Some(CustomTemplate) {
                rows.push(vec![CustomTemplate]);
                self.append_picker_options(&mut rows, CustomTemplate);
                rows.push(vec![LoadWidgetTemplate, CustomPin]);
            } else {
                rows.push(vec![CustomTemplate, LoadWidgetTemplate, CustomPin]);
            }
        }
        rows.push(vec![CustomName]);
        if let Some(draft) = &self.custom.draft
            && draft.simple_source()
        {
            rows.push(vec![CustomSourceHeading]);
            rows.push(vec![CustomCommandSource, CustomPublishedSource]);
            if draft.published_source {
                rows.push(vec![CustomPublish]);
            } else {
                rows.extend([
                    vec![CustomExecutable],
                    vec![CustomArguments],
                    vec![CustomInterval, CustomOutput],
                ]);
                self.append_picker_options(&mut rows, CustomOutput);
            }
        } else {
            rows.push(vec![CustomSourceInAdvanced]);
        }
        let count = self.custom.observed_keys().count();
        if count > 0 {
            rows.push(vec![CustomObservedHeading]);
            rows.extend(
                (0..count)
                    .map(|index| vec![CustomObservedKey(index), CustomObservedDetailKey(index)]),
            );
        }
        if !self.custom.missing_preview_fields().is_empty() {
            rows.push(vec![CustomMissingPreviewFields]);
        }
        if self.custom.preview_stale
            || self
                .custom
                .preview
                .as_ref()
                .is_some_and(|result| result.level == daedalus_proto::StatusLevel::Error)
        {
            rows.push(vec![CustomPreviewFreshness]);
        }
        rows.push(vec![CustomToggleFieldSelectors]);
        if self
            .custom
            .draft
            .as_ref()
            .is_some_and(|draft| draft.show_field_selectors)
        {
            rows.extend([vec![CustomSummary], vec![CustomDetails]]);
        }
        rows.push(vec![CustomUrl]);
        rows.push(vec![CustomPrimaryAction]);
        self.append_picker_options(&mut rows, CustomPrimaryAction);
        if self.template_edit.is_none() {
            rows.push(vec![CustomSaveTemplate]);
        }
        rows.push(vec![CustomBack, CustomPreview, CustomSave]);
        rows
    }

    pub(in crate::settings) fn select_widget_editor_page(
        &mut self,
        control: Control,
    ) -> SettingsAction {
        let Some(current) = self.widget_editor_page() else {
            return SettingsAction::None;
        };
        if control == current {
            return SettingsAction::None;
        }
        if control == CustomAdvanced {
            return self.apply_custom_control(CustomAdvanced);
        }
        if self.guard_definition_exit() {
            return SettingsAction::None;
        }
        if let Err(message) = self.commit_widget_advanced_fields() {
            self.error = Some(message);
            return SettingsAction::None;
        }
        let draft = self.custom.draft.as_mut().expect("visible widget editor");
        draft.advanced_fields = None;
        self.custom.advanced = false;
        draft.editing_appearance = control == CustomAppearance;
        draft.set_elements_active(control == CustomElements);
        SettingsAction::None
    }

    pub(super) fn definition_label(&self, control: Control) -> Option<String> {
        let draft = self.custom.draft.as_ref();
        let appearance = draft.map(|draft| &draft.definition.display.appearance);
        Some(match control {
            CustomTemplate => format!("Template · {}", self.widget_template_picker_text()),
            ChooseWidgetTemplate(index) => match index {
                Some(index) => self
                    .custom
                    .widget_template_options()
                    .nth(index)?
                    .name
                    .clone(),
                None => "No template".into(),
            },
            LoadWidgetTemplate => "Load template".into(),
            CustomOutput => format!(
                "Output · {}",
                draft
                    .map_or(WidgetOutputChoice::ExitStatus, |draft| {
                        WidgetOutputChoice::from_output(&draft.output)
                    })
                    .label()
            ),
            ChooseWidgetOutput(choice) => choice.label().into(),
            CustomEditorDefinition => "Definition".into(),
            CustomPreview => "Preview widget".into(),
            StyleChoice(style) => match style {
                WidgetStyle::Badge => "Badge",
                WidgetStyle::Button => "Button",
                WidgetStyle::Led => "LED",
            }
            .into(),
            DensityChoice(density) => match density {
                WidgetDensity::Compact => "Compact",
                WidgetDensity::Standard => "Standard",
                WidgetDensity::Spacious => "Spacious",
            }
            .into(),
            SurfaceChoice(surface) => match surface {
                WidgetSurface::Automatic => "Automatic",
                WidgetSurface::Flat => "Flat",
                WidgetSurface::Outline => "Outline",
            }
            .into(),
            StatusChoice(status) => match status {
                WidgetStatusPresentation::LightAndText => "Light + text",
                WidgetStatusPresentation::Light => "Light only",
                WidgetStatusPresentation::Text => "Text only",
            }
            .into(),
            CustomAppearance => "Appearance".into(),
            CustomElements => "Elements".into(),
            CustomDensity => format!(
                "Density · {} ↻",
                match appearance
                    .map(|appearance| appearance.density)
                    .unwrap_or_default()
                {
                    WidgetDensity::Compact => "Compact",
                    WidgetDensity::Standard => "Standard",
                    WidgetDensity::Spacious => "Spacious",
                }
            ),
            CustomSurface => format!(
                "Surface · {} ↻",
                match appearance
                    .map(|appearance| appearance.surface)
                    .unwrap_or_default()
                {
                    WidgetSurface::Automatic => "Automatic",
                    WidgetSurface::Flat => "Flat",
                    WidgetSurface::Outline => "Outline",
                }
            ),
            CustomStatusPresentation => format!(
                "Status · {} ↻",
                match appearance
                    .map(|appearance| appearance.status)
                    .unwrap_or_default()
                {
                    WidgetStatusPresentation::LightAndText => "Light + text",
                    WidgetStatusPresentation::Light => "Light only",
                    WidgetStatusPresentation::Text => "Text only",
                }
            ),
            CustomStyle => format!(
                "Style · {} ↻",
                match draft
                    .map(|draft| draft.definition.display.style)
                    .unwrap_or_default()
                {
                    WidgetStyle::Badge => "Badge",
                    WidgetStyle::Button => "Button",
                    WidgetStyle::Led => "LED",
                }
            ),
            CustomPrimaryAction => format!(
                "On click · {}",
                draft
                    .and_then(|draft| draft.primary_action_label())
                    .unwrap_or_else(|| "View details".into())
            ),
            ChooseWidgetAction(None) => "View details".into(),
            ChooseWidgetAction(Some(index)) => {
                draft?.available_actions().into_iter().nth(index)?.label
            }
            CustomAdvanced => "Advanced".into(),
            CustomOpenDefinition => "Edit full definition".into(),
            CustomDiscardDefinition => "Discard JSON edits".into(),
            CustomApplyDefinition => "Apply definition to draft".into(),
            CustomReloadDefinition if self.template_edit.is_some() => {
                if self.saved_library_template().is_some() {
                    "Load current definition".into()
                } else {
                    "Keep as new template".into()
                }
            }
            CustomReloadDefinition => {
                if self.custom.saved_widget_for_draft().is_some() {
                    "Load current definition".into()
                } else {
                    "Keep as new widget".into()
                }
            }
            CustomSave if self.template_edit.is_some() => {
                if self.template_save_pending() {
                    "Saving template…".into()
                } else {
                    "Save template".into()
                }
            }
            CustomSave if self.custom.is_saving_widget() => "Saving widget…".into(),
            CustomSave => "Save widget".into(),
            CustomSaveTemplate => "Save as template".into(),
            _ => return None,
        })
    }

    pub fn widget_exit_prompt(&self) -> Option<&'static str> {
        self.widget_exit_confirmation
            .as_ref()
            .map(|_| "Discard unsaved changes?")
    }

    pub(in crate::settings) fn request_widget_exit(&mut self, return_focus: Control) -> bool {
        if self.widget_editor_page().is_none() {
            return false;
        }
        if self.custom.is_saving_widget() || self.template_save_pending() {
            return true;
        }
        let Some(draft) = &self.custom.draft else {
            return false;
        };
        if !draft.has_unsaved_edits() {
            return false;
        }
        let preserve_selection = return_focus == self.focus;
        self.widget_exit_confirmation = Some(crate::settings::WidgetExitConfirmation {
            return_focus,
            select_all: preserve_selection && self.select_all,
            from_end: if preserve_selection { self.from_end } else { 0 },
        });
        self.set_focus(CustomKeepEditing);
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub(in crate::settings) fn guard_definition_exit(&mut self) -> bool {
        if !self.custom.advanced
            || self.custom.definition_json == self.custom.definition_json_baseline
        {
            return false;
        }
        self.focus = CustomDefinition;
        self.error = Some("Apply the definition to the draft or discard JSON edits first.".into());
        true
    }

    /// Runs the checks that must pass before `control` submits the draft,
    /// moving focus to the first invalid field.
    fn validate_for_submit(&mut self, control: Control) -> Result<(), String> {
        if matches!(control, CustomOpenDefinition | CustomPreview | CustomSave) {
            self.commit_widget_advanced_fields()?;
        }
        if matches!(control, CustomSave | CustomPreview | CustomSaveTemplate)
            && self
                .custom
                .draft
                .as_ref()
                .is_some_and(|draft| draft.widget.name.trim().is_empty())
        {
            self.select_widget_editor_page(CustomEditorDefinition);
            self.focus = CustomName;
            self.select_all = true;
            self.from_end = 0;
            self.invalid_field = Some(CustomName);
            let kind = if self.template_edit.is_some() {
                "template"
            } else {
                "widget"
            };
            return Err(format!("Enter a name for the {kind}."));
        }
        let editor = &mut self.custom;
        if (matches!(control, CustomSave | CustomSaveTemplate | CustomPreview)
            || (control == CustomAdvanced && !editor.advanced))
            && let Some(draft) = &mut editor.draft
        {
            if let Err(error) = draft.validated_appearance() {
                let field = match error {
                    AppearanceInputError::Accent => CustomAccent,
                    AppearanceInputError::Width => CustomWidth,
                };
                draft.editing_appearance = true;
                draft.set_elements_active(false);
                self.focus_invalid(field);
                return Err(error.to_string());
            }
            if draft.show_all_elements
                && let Some((index, error)) = draft
                    .elements
                    .iter()
                    .enumerate()
                    .filter(|(_, element)| element.element_kind() == WidgetElementKind::Progress)
                    .find_map(|(index, element)| {
                        element.progress_maximum().err().map(|error| (index, error))
                    })
            {
                let field = ElementCard(index, ElementCardControl::Maximum);
                draft.editing_element = Some(index);
                draft.editing_appearance = false;
                self.focus_invalid(field);
                return Err(error);
            }
        }
        if control == CustomSave
            && let Some(message) = self.reveal_duplicate_draft_id()?
        {
            return Err(message.into());
        }
        Ok(())
    }

    /// Leaves the JSON editor and focuses `field` as invalid.
    fn focus_invalid(&mut self, field: Control) {
        self.custom.advanced = false;
        if let Some(draft) = &mut self.custom.draft {
            draft.advanced_fields = None;
        }
        self.focus = field;
        self.select_all = true;
        self.invalid_field = Some(field);
    }

    pub(super) fn definition_command(
        &mut self,
        id: WorkspaceId,
        control: Control,
    ) -> Result<Option<ClientMessage>, String> {
        self.validate_for_submit(control)?;
        let editor = &mut self.custom;
        match control {
            CustomReloadDefinition if self.template_edit.is_some() => {
                self.reload_library_template();
                if let Some(message) = self.reveal_duplicate_draft_id()? {
                    self.error = Some(message.into());
                }
            }
            CustomSave if self.template_edit.is_some() => {
                return self.template_save_request().map(Some);
            }
            CustomTemplate => self.toggle_picker(control),
            ChooseWidgetTemplate(index) => {
                editor.stage_widget_template(index);
                self.finish_picker_choice(CustomTemplate);
            }
            LoadWidgetTemplate => {
                self.template_notice = Some(editor.load_widget_template()?);
            }
            StyleChoice(style) => {
                if let Some(draft) = &mut editor.draft {
                    draft.definition.display.style = style;
                }
            }
            DensityChoice(density) => {
                if let Some(draft) = &mut editor.draft {
                    draft.definition.display.appearance.density = density;
                }
            }
            SurfaceChoice(surface) => {
                if let Some(draft) = &mut editor.draft {
                    draft.definition.display.appearance.surface = surface;
                }
            }
            StatusChoice(status) => {
                if let Some(draft) = &mut editor.draft {
                    draft.definition.display.appearance.status = status;
                }
            }
            CustomDensity => {
                if let Some(draft) = &mut editor.draft {
                    let density = &mut draft.definition.display.appearance.density;
                    *density = next_density(*density);
                }
            }
            CustomSurface => {
                if let Some(draft) = &mut editor.draft {
                    let surface = &mut draft.definition.display.appearance.surface;
                    *surface = next_surface(*surface);
                }
            }
            CustomStatusPresentation => {
                if let Some(draft) = &mut editor.draft {
                    let status = &mut draft.definition.display.appearance.status;
                    *status = next_status_presentation(*status);
                }
            }
            CustomStyle => {
                if let Some(draft) = &mut editor.draft {
                    let style = &mut draft.definition.display.style;
                    *style = next_style(*style);
                }
            }
            CustomOutput | CustomPrimaryAction => self.toggle_picker(control),
            ChooseWidgetAction(index) => {
                if let Some(draft) = &mut editor.draft {
                    draft.definition.display.primary_action = index.and_then(|index| {
                        draft
                            .available_actions()
                            .into_iter()
                            .nth(index)
                            .map(|action| action.id)
                    });
                }
                self.finish_picker_choice(CustomPrimaryAction);
            }
            CustomAdvanced => {
                if let Some(draft) = &mut editor.draft {
                    draft.open_advanced_fields()?;
                    self.focus = CustomOpenDefinition;
                }
            }
            CustomOpenDefinition => {
                if let Some(draft) = &editor.draft {
                    let definition = draft.build_definition()?;
                    editor.definition_json = serde_json::to_string_pretty(&definition)
                        .map_err(|error| error.to_string())?;
                    editor
                        .definition_json_baseline
                        .clone_from(&editor.definition_json);
                    editor.advanced = true;
                    self.focus = CustomDefinition;
                    self.from_end = editor.definition_json.len();
                    self.editor_scroll_line = None;
                }
            }
            CustomDiscardDefinition => {
                editor.advanced = false;
                self.focus = CustomOpenDefinition;
            }
            CustomApplyDefinition => {
                let definition =
                    serde_json::from_str(&editor.definition_json).map_err(|error| {
                        self.focus = CustomDefinition;
                        self.invalid_field = Some(CustomDefinition);
                        self.editor_scroll_line = None;
                        error.to_string()
                    })?;
                if let Some(draft) = editor.draft.as_mut() {
                    draft.advanced_fields = Some(
                        AdvancedFields::new(&draft.widget.id, &definition)
                            .map_err(|error| error.to_string())?,
                    );
                    draft.replace_definition(definition);
                }
                editor.advanced = false;
                self.focus = CustomOpenDefinition;
            }
            CustomReloadDefinition => {
                if let Some(loaded) = editor.reload_widget_draft() {
                    if loaded {
                        self.editor_scroll_line = None;
                        self.focus = CustomName;
                        self.select_all = true;
                    } else {
                        self.focus = match self.widget_editor_page() {
                            Some(CustomAdvanced) if self.custom.advanced => CustomDefinition,
                            Some(CustomAdvanced) => CustomOpenDefinition,
                            Some(CustomElements) => CustomElements,
                            Some(CustomAppearance) => CustomAppearance,
                            _ => CustomName,
                        };
                    }
                    if let Some(message) = self.reveal_duplicate_draft_id()? {
                        self.error = Some(message.into());
                    }
                }
            }
            ChooseWidgetOutput(choice) => {
                if let Some(draft) = &mut editor.draft
                    && WidgetOutputChoice::from_output(&draft.output) != choice
                {
                    draft.change_source = true;
                    draft.output = choice.output();
                }
                self.finish_picker_choice(CustomOutput);
            }
            CustomPreview => {
                let widget = editor
                    .draft
                    .as_ref()
                    .ok_or("Open a widget to test it")?
                    .build()?;
                // Show the result in the draft's existing preview surface.
                // Unapplied JSON is rejected before this command runs.
                editor.advanced = false;
                return Ok(Some(ClientMessage::PreviewWidget {
                    workspace_id: id,
                    name: widget.name,
                    definition: widget.definition.unwrap_or_default(),
                }));
            }
            CustomSave => return editor.save(id).map(Some),
            CustomSaveTemplate => {
                let (name, definition) = if let Some(draft) = &editor.draft {
                    let widget = draft.build()?;
                    (widget.name, widget.definition.unwrap_or_default())
                } else {
                    let widget = editor
                        .selected()
                        .ok_or("Select a widget to save as a template")?;
                    let definition = editor
                        .state
                        .as_ref()
                        .and_then(|state| state.document.widget_definition(widget))
                        .ok_or("No widget definition")?;
                    (widget.name.clone(), definition.clone())
                };
                let mut templates = editor.library.templates.clone();
                templates.push(WidgetTemplate {
                    id: uuid::Uuid::new_v4().to_string(),
                    name,
                    definition,
                });
                return Ok(Some(ClientMessage::UpdateWidgetTemplates {
                    revision: editor.library.revision,
                    templates,
                }));
            }
            _ => {}
        }
        Ok(None)
    }

    fn reveal_duplicate_draft_id(&mut self) -> Result<Option<&'static str>, String> {
        let Some(draft) = self.custom.draft.as_mut().filter(|draft| !draft.existing) else {
            return Ok(None);
        };
        let id = draft
            .advanced_fields
            .as_ref()
            .map_or(draft.widget.id.as_str(), |fields| {
                fields.value(AdvancedField::Id)
            })
            .trim();
        let message = if self.template_edit.is_some() {
            self.custom
                .library
                .templates
                .iter()
                .any(|entry| entry.id == id)
                .then_some("A template with that ID already exists. Choose a different ID.")
        } else {
            self.custom
                .state
                .as_ref()
                .is_some_and(|state| state.document.widgets.iter().any(|entry| entry.id == id))
                .then_some("A widget with that ID already exists. Choose a different ID.")
        };
        if message.is_some()
            && (!self.custom.advanced
                || self.custom.definition_json == self.custom.definition_json_baseline)
        {
            draft.open_advanced_fields()?;
            self.custom.advanced = false;
            let field = CustomAdvancedField(AdvancedField::Id);
            self.focus = field;
            self.select_all = true;
            self.from_end = 0;
            self.editor_scroll_line = None;
            self.invalid_field = Some(field);
        }
        Ok(message)
    }

    fn commit_widget_advanced_fields(&mut self) -> Result<(), String> {
        let Some(draft) = &mut self.custom.draft else {
            return Ok(());
        };
        draft.commit_advanced_fields().map_err(|(field, message)| {
            let control = CustomAdvancedField(field);
            self.focus = control;
            self.select_all = true;
            self.from_end = 0;
            self.invalid_field = Some(control);
            message
        })
    }
}

fn next_density(density: WidgetDensity) -> WidgetDensity {
    match density {
        WidgetDensity::Compact => WidgetDensity::Standard,
        WidgetDensity::Standard => WidgetDensity::Spacious,
        WidgetDensity::Spacious => WidgetDensity::Compact,
    }
}

fn next_surface(surface: WidgetSurface) -> WidgetSurface {
    match surface {
        WidgetSurface::Automatic => WidgetSurface::Flat,
        WidgetSurface::Flat => WidgetSurface::Outline,
        WidgetSurface::Outline => WidgetSurface::Automatic,
    }
}

fn next_status_presentation(status: WidgetStatusPresentation) -> WidgetStatusPresentation {
    match status {
        WidgetStatusPresentation::LightAndText => WidgetStatusPresentation::Light,
        WidgetStatusPresentation::Light => WidgetStatusPresentation::Text,
        WidgetStatusPresentation::Text => WidgetStatusPresentation::LightAndText,
    }
}

fn next_style(style: WidgetStyle) -> WidgetStyle {
    match style {
        WidgetStyle::Badge => WidgetStyle::Button,
        WidgetStyle::Button => WidgetStyle::Led,
        WidgetStyle::Led => WidgetStyle::Badge,
    }
}
