use super::{Control, SettingsAction, SettingsDialog};
use crate::settings::{ElementCardControl, WidgetElementKind, WidgetOutputChoice};
use crate::widget_editor::AppearanceInputError;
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
        rows.extend([
            vec![CustomName],
            vec![CustomExecutable, CustomPublish],
            vec![CustomArguments],
            vec![CustomInterval, CustomOutput],
        ]);
        self.append_picker_options(&mut rows, CustomOutput);
        rows.extend([vec![CustomSummary], vec![CustomDetails], vec![CustomUrl]]);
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
        let draft = self.custom.draft.as_mut().expect("visible widget editor");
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

    pub(super) fn definition_command(
        &mut self,
        id: WorkspaceId,
        control: Control,
    ) -> Result<Option<ClientMessage>, String> {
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
                self.focus = field;
                self.select_all = true;
                self.invalid_field = Some(field);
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
                self.focus = field;
                self.select_all = true;
                self.invalid_field = Some(field);
                return Err(error);
            }
        }
        match control {
            CustomReloadDefinition if self.template_edit.is_some() => {
                self.reload_library_template()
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
                    *density = match *density {
                        WidgetDensity::Compact => WidgetDensity::Standard,
                        WidgetDensity::Standard => WidgetDensity::Spacious,
                        WidgetDensity::Spacious => WidgetDensity::Compact,
                    };
                }
            }
            CustomSurface => {
                if let Some(draft) = &mut editor.draft {
                    let surface = &mut draft.definition.display.appearance.surface;
                    *surface = match *surface {
                        WidgetSurface::Automatic => WidgetSurface::Flat,
                        WidgetSurface::Flat => WidgetSurface::Outline,
                        WidgetSurface::Outline => WidgetSurface::Automatic,
                    };
                }
            }
            CustomStatusPresentation => {
                if let Some(draft) = &mut editor.draft {
                    let status = &mut draft.definition.display.appearance.status;
                    *status = match *status {
                        WidgetStatusPresentation::LightAndText => WidgetStatusPresentation::Light,
                        WidgetStatusPresentation::Light => WidgetStatusPresentation::Text,
                        WidgetStatusPresentation::Text => WidgetStatusPresentation::LightAndText,
                    };
                }
            }
            CustomStyle => {
                if let Some(draft) = &mut editor.draft {
                    let style = &mut draft.definition.display.style;
                    *style = match *style {
                        WidgetStyle::Badge => WidgetStyle::Button,
                        WidgetStyle::Button => WidgetStyle::Led,
                        WidgetStyle::Led => WidgetStyle::Badge,
                    };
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
                    let definition = draft.build_definition()?;
                    editor.definition_json = serde_json::to_string_pretty(&definition)
                        .map_err(|error| error.to_string())?;
                    editor
                        .definition_json_baseline
                        .clone_from(&editor.definition_json);
                    draft.editing_appearance = false;
                    draft.set_elements_active(false);
                    editor.advanced = true;
                    self.focus = CustomDefinition;
                    self.from_end = editor.definition_json.len();
                    self.definition_scroll_line = None;
                }
            }
            CustomDiscardDefinition => {
                editor.advanced = false;
                self.focus = CustomEditorDefinition;
            }
            CustomApplyDefinition => {
                let definition =
                    serde_json::from_str(&editor.definition_json).map_err(|error| {
                        self.focus = CustomDefinition;
                        self.invalid_field = Some(CustomDefinition);
                        self.definition_scroll_line = None;
                        error.to_string()
                    })?;
                if let Some(draft) = editor.draft.as_mut() {
                    draft.replace_definition(definition);
                }
                editor.advanced = false;
                self.focus = CustomName;
            }
            CustomReloadDefinition => {
                if let Some(loaded) = editor.reload_widget_draft() {
                    if loaded {
                        self.definition_scroll_line = None;
                        self.focus = CustomName;
                        self.select_all = true;
                    } else {
                        self.focus = match self.widget_editor_page() {
                            Some(CustomAdvanced) => CustomDefinition,
                            Some(CustomElements) => CustomElements,
                            Some(CustomAppearance) => CustomAppearance,
                            _ => CustomName,
                        };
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
                let widget = editor
                    .draft
                    .as_ref()
                    .ok_or("Open a widget to save it as a template")?
                    .build()?;
                let mut templates = editor.library.templates.clone();
                templates.push(WidgetTemplate {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: widget.name,
                    definition: widget.definition.unwrap_or_default(),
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
}
