use super::{Control, SettingsDialog};
use crate::widget_editor::{WidgetDraft, WidgetElementKind};
use Control::*;
use daedalus_proto::workbench::{WidgetElement, WidgetField};

pub(super) fn is_text_field(control: Control) -> bool {
    matches!(
        control,
        CustomElementText
            | CustomElementSource
            | CustomElementField
            | CustomElementCaption
            | CustomElementMax
            | CustomElementActionId
    )
}

impl SettingsDialog {
    pub(super) fn element_rows(
        &self,
        pages: Vec<Control>,
        draft: &WidgetDraft,
    ) -> Vec<Vec<Control>> {
        let mut rows = vec![
            pages,
            vec![
                CustomElementAddLabel,
                CustomElementAddStatus,
                CustomElementAddCounter,
                CustomElementAddProgress,
                CustomElementAddButton,
            ],
        ];
        if draft.elements.len() > 1 {
            rows.push(vec![CustomElementTarget, GoToWidgetElement]);
            self.append_picker_options(&mut rows, CustomElementTarget);
            rows.push(vec![CustomElementPrev, CustomElementNext]);
        }
        if let Some(selected) = draft.selected_element() {
            rows.push(vec![CustomElementPosition]);
            rows.push(vec![CustomElementType]);
            self.append_picker_options(&mut rows, CustomElementType);
            match selected.element {
                WidgetElement::Label { .. } => rows.push(vec![CustomElementText]),
                WidgetElement::Counter { .. } | WidgetElement::Progress { .. } => {
                    rows.extend([
                        vec![CustomElementSource, CustomElementField],
                        vec![CustomElementCaption],
                    ]);
                    if matches!(selected.element, WidgetElement::Progress { .. }) {
                        rows.push(vec![CustomElementMax]);
                    }
                }
                WidgetElement::Button { .. } => {
                    if !draft.available_actions().is_empty() {
                        rows.push(vec![CustomElementAction]);
                        self.append_picker_options(&mut rows, CustomElementAction);
                    }
                    rows.push(vec![CustomElementActionId]);
                }
                WidgetElement::Status => {}
            }
            rows.push(vec![
                CustomElementEarlier,
                CustomElementLater,
                CustomElementRemove,
            ]);
        }
        rows.push(vec![CustomBack, CustomPreview, CustomSave]);
        rows
    }

    pub(super) fn element_label(&self, control: Control) -> Option<String> {
        let draft = self.custom.draft.as_ref()?;
        Some(match control {
            CustomElementAddLabel => "+ Label".into(),
            CustomElementAddStatus => "+ Status".into(),
            CustomElementAddCounter => "+ Counter".into(),
            CustomElementAddProgress => "+ Progress".into(),
            CustomElementAddButton => "+ Button".into(),
            CustomElementTarget => format!(
                "Go to element · {}",
                draft
                    .element_target
                    .and_then(|index| self.element_label(ChooseWidgetElement(index)))
                    .unwrap_or_else(|| "Choose element".into())
            ),
            ChooseWidgetElement(index) => format!(
                "Element {} · {}",
                index + 1,
                draft.elements.get(index)?.kind()
            ),
            GoToWidgetElement => "Go".into(),
            CustomElementPosition => format!(
                "{} · {} of {}",
                draft.selected_element()?.kind(),
                draft.editing_element? + 1,
                draft.elements.len()
            ),
            CustomElementType => format!("Element type · {}", draft.selected_element()?.kind()),
            ChooseWidgetElementKind(kind) => kind.label().into(),
            CustomElementPrev => "Previous element".into(),
            CustomElementNext => "Next element".into(),
            CustomElementEarlier => "Move up".into(),
            CustomElementLater => "Move down".into(),
            CustomElementRemove => "Remove element".into(),
            CustomElementAction => {
                let WidgetElement::Button { action } = &draft.selected_element()?.element else {
                    return None;
                };
                let label = draft
                    .available_actions()
                    .into_iter()
                    .find(|candidate| candidate.id == *action)
                    .map_or_else(|| "Select an action".into(), |candidate| candidate.label);
                format!("Action · {label}")
            }
            ChooseWidgetElementAction(index) => {
                draft.available_actions().into_iter().nth(index)?.label
            }
            _ => return None,
        })
    }

    pub(super) fn element_enabled(&self, control: Control) -> Option<bool> {
        let draft = self.custom.draft.as_ref()?;
        let index = draft.editing_element.unwrap_or_default();
        let is_elements = self.widget_editor_page() == Some(CustomElements);
        Some(match control {
            CustomElementPosition => false,
            CustomElementAddButton => is_elements,
            CustomElementTarget => is_elements && draft.elements.len() > 1,
            ChooseWidgetElement(target) => {
                self.picker_trigger() == Some(CustomElementTarget) && target < draft.elements.len()
            }
            GoToWidgetElement => {
                is_elements
                    && draft
                        .element_target
                        .is_some_and(|target| target < draft.elements.len())
            }
            CustomElementType => is_elements && draft.selected_element().is_some(),
            ChooseWidgetElementKind(_) => self.picker_trigger() == Some(CustomElementType),
            CustomElementActionId | CustomElementAction => {
                is_elements
                    && draft
                        .selected_element()
                        .is_some_and(|entry| matches!(entry.element, WidgetElement::Button { .. }))
                    && (control == CustomElementActionId || !draft.available_actions().is_empty())
            }
            ChooseWidgetElementAction(action) => {
                self.picker_trigger() == Some(CustomElementAction)
                    && action < draft.available_actions().len()
            }
            CustomElementPrev | CustomElementEarlier => index > 0,
            CustomElementNext | CustomElementLater => index + 1 < draft.elements.len(),
            CustomElementRemove => draft.selected_element().is_some(),
            _ => return None,
        })
    }

    pub(super) fn element_value(&self, control: Control) -> Option<&str> {
        let selected = self.custom.draft.as_ref()?.selected_element()?;
        let field = selected.element.value_field();
        Some(match control {
            CustomElementText => match &selected.element {
                WidgetElement::Label { text } => text,
                _ => return None,
            },
            CustomElementSource => &field?.source,
            CustomElementField => &field?.field,
            CustomElementCaption if field.is_some() => &selected.caption,
            CustomElementMax if matches!(selected.element, WidgetElement::Progress { .. }) => {
                &selected.maximum
            }
            CustomElementActionId => match &selected.element {
                WidgetElement::Button { action } => action,
                _ => return None,
            },
            _ => return None,
        })
    }

    pub(super) fn element_field(&mut self) -> Option<&mut String> {
        let selected = self.custom.draft.as_mut()?.selected_element_mut()?;
        Some(match self.focus {
            CustomElementText => match &mut selected.element {
                WidgetElement::Label { text } => text,
                _ => return None,
            },
            CustomElementSource => &mut selected.value_field_mut()?.source,
            CustomElementField => &mut selected.value_field_mut()?.field,
            CustomElementCaption if selected.element.value_field().is_some() => {
                &mut selected.caption
            }
            CustomElementMax if matches!(selected.element, WidgetElement::Progress { .. }) => {
                &mut selected.maximum
            }
            CustomElementActionId => match &mut selected.element {
                WidgetElement::Button { action } => action,
                _ => return None,
            },
            _ => return None,
        })
    }

    pub(super) fn apply_element_control(&mut self, control: Control) -> bool {
        if matches!(
            control,
            CustomElementTarget | CustomElementType | CustomElementAction
        ) {
            self.toggle_picker(control);
            return true;
        }
        let Some(draft) = &mut self.custom.draft else {
            return false;
        };
        if let Some((element, focus)) = new_element(draft, control) {
            draft.add_element(element);
            self.focus = focus;
            self.select_all = is_text_field(focus);
            self.custom.clear_preview();
            return true;
        }
        let index = draft.editing_element.unwrap_or_default();
        match control {
            ChooseWidgetElement(target) => {
                draft.element_target = Some(target);
                self.finish_picker_choice(CustomElementTarget);
            }
            GoToWidgetElement => {
                draft.editing_element = draft.element_target;
                let focus = element_edit_focus(draft);
                self.set_focus(focus);
            }
            ChooseWidgetElementKind(kind) => {
                let changed = draft
                    .selected_element_mut()
                    .is_some_and(|entry| entry.change_kind(kind));
                if changed {
                    self.custom.clear_preview();
                }
                self.finish_picker_choice(CustomElementType);
            }
            CustomElementPrev | CustomElementNext => {
                draft.editing_element = Some(if control == CustomElementPrev {
                    index - 1
                } else {
                    index + 1
                });
                if !self.enabled(control) {
                    self.focus = if control == CustomElementPrev {
                        CustomElementNext
                    } else {
                        CustomElementPrev
                    };
                }
            }
            CustomElementEarlier | CustomElementLater => {
                let next = if control == CustomElementEarlier {
                    index - 1
                } else {
                    index + 1
                };
                draft.elements.swap(index, next);
                draft.editing_element = Some(next);
                draft.element_target = draft.element_target.map(|target| {
                    if target == index {
                        next
                    } else if target == next {
                        index
                    } else {
                        target
                    }
                });
                self.custom.clear_preview();
                if !self.enabled(control) {
                    self.focus = if control == CustomElementEarlier {
                        CustomElementLater
                    } else {
                        CustomElementEarlier
                    };
                }
            }
            CustomElementRemove => {
                draft.elements.remove(index);
                draft.editing_element = Some(index.min(draft.elements.len().saturating_sub(1)));
                draft.element_target = draft.element_target.and_then(|target| {
                    (target != index).then(|| target - usize::from(target > index))
                });
                self.focus = element_edit_focus(draft);
                self.select_all = is_text_field(self.focus);
                self.custom.clear_preview();
            }
            ChooseWidgetElementAction(index) => {
                let selected = draft.available_actions().into_iter().nth(index);
                if let Some(selected) = selected
                    && let Some(entry) = draft.selected_element_mut()
                    && let WidgetElement::Button { action } = &mut entry.element
                {
                    *action = selected.id;
                    self.custom.clear_preview();
                }
                self.finish_picker_choice(CustomElementAction);
            }
            control if is_text_field(control) => self.select_all = true,
            _ => return false,
        }
        true
    }
}

fn new_element(draft: &WidgetDraft, control: Control) -> Option<(WidgetElement, Control)> {
    let field = || WidgetField {
        source: draft
            .definition
            .sources
            .first()
            .map_or("main", |source| source.id.as_str())
            .into(),
        field: "count".into(),
        label: None,
    };
    Some(match control {
        CustomElementAddLabel => (
            WidgetElement::Label {
                text: String::new(),
            },
            CustomElementText,
        ),
        CustomElementAddStatus => (WidgetElement::Status, CustomElementAddStatus),
        CustomElementAddCounter => (
            WidgetElement::Counter { field: field() },
            CustomElementField,
        ),
        CustomElementAddProgress => (
            WidgetElement::Progress {
                field: field(),
                max: 100,
            },
            CustomElementField,
        ),
        CustomElementAddButton => (
            WidgetElement::Button {
                action: draft
                    .available_actions()
                    .into_iter()
                    .next()
                    .map_or_else(String::new, |option| option.id),
            },
            CustomElementActionId,
        ),
        _ => return None,
    })
}

fn element_edit_focus(draft: &WidgetDraft) -> Control {
    match draft.selected_element().map(|entry| entry.element_kind()) {
        Some(WidgetElementKind::Label) => CustomElementText,
        Some(WidgetElementKind::Counter | WidgetElementKind::Progress) => CustomElementField,
        Some(WidgetElementKind::Button) => CustomElementActionId,
        Some(WidgetElementKind::Status) => CustomElementType,
        None => CustomElementAddLabel,
    }
}
