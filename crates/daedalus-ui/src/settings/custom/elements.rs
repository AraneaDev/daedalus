use super::{Control, SettingsDialog};
use crate::widget_editor::{WidgetDraft, WidgetElementKind};
use Control::*;
use daedalus_proto::workbench::{WidgetElement, WidgetField};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElementCardControl {
    Heading,
    Type,
    ChooseKind(WidgetElementKind),
    Text,
    Source,
    Field,
    Caption,
    Maximum,
    Action,
    ChooseAction(usize),
    ActionId,
    MoveUp,
    MoveDown,
    Remove,
}

impl Control {
    pub fn element_card_index(self) -> Option<usize> {
        match self {
            ElementCard(index, _) => Some(index),
            _ => None,
        }
    }

    pub(crate) fn element_base(self) -> Self {
        let ElementCard(_, field) = self else {
            return self;
        };
        match field {
            ElementCardControl::Heading => CustomElementPosition,
            ElementCardControl::Type => CustomElementType,
            ElementCardControl::ChooseKind(kind) => ChooseWidgetElementKind(kind),
            ElementCardControl::Text => CustomElementText,
            ElementCardControl::Source => CustomElementSource,
            ElementCardControl::Field => CustomElementField,
            ElementCardControl::Caption => CustomElementCaption,
            ElementCardControl::Maximum => CustomElementMax,
            ElementCardControl::Action => CustomElementAction,
            ElementCardControl::ChooseAction(index) => ChooseWidgetElementAction(index),
            ElementCardControl::ActionId => CustomElementActionId,
            ElementCardControl::MoveUp => CustomElementEarlier,
            ElementCardControl::MoveDown => CustomElementLater,
            ElementCardControl::Remove => CustomElementRemove,
        }
    }

    pub(crate) fn in_element_card(self, index: usize) -> Self {
        let field = match self {
            CustomElementPosition => ElementCardControl::Heading,
            CustomElementType => ElementCardControl::Type,
            ChooseWidgetElementKind(kind) => ElementCardControl::ChooseKind(kind),
            CustomElementText => ElementCardControl::Text,
            CustomElementSource => ElementCardControl::Source,
            CustomElementField => ElementCardControl::Field,
            CustomElementCaption => ElementCardControl::Caption,
            CustomElementMax => ElementCardControl::Maximum,
            CustomElementAction => ElementCardControl::Action,
            ChooseWidgetElementAction(index) => ElementCardControl::ChooseAction(index),
            CustomElementActionId => ElementCardControl::ActionId,
            CustomElementEarlier => ElementCardControl::MoveUp,
            CustomElementLater => ElementCardControl::MoveDown,
            CustomElementRemove => ElementCardControl::Remove,
            _ => return self,
        };
        ElementCard(index, field)
    }
}

pub(super) fn is_text_field(control: Control) -> bool {
    matches!(
        control.element_base(),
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
        if draft.preview_only {
            let mut rows = vec![pages, vec![CustomToggleElementPreview]];
            if !self.custom.has_current_widget_test() {
                rows.push(vec![CustomPreviewFreshness]);
            }
            rows.push(vec![CustomBack, CustomPreview, CustomSave]);
            return rows;
        }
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
        if draft.selected_element().is_some() {
            let mut view = vec![CustomElementPosition];
            if draft.elements.len() > 1 {
                view.push(ToggleAllWidgetElements);
            }
            rows.push(view);
            let has_actions = !draft.available_actions().is_empty();
            if draft.show_all_elements {
                for (index, entry) in draft.elements.iter().enumerate() {
                    rows.push(vec![ElementCard(index, ElementCardControl::Heading)]);
                    self.element_card_rows(&mut rows, &entry.element, Some(index), has_actions);
                }
            } else if let Some(entry) = draft.selected_element() {
                self.element_card_rows(&mut rows, &entry.element, None, has_actions);
            }
        }
        rows.push(vec![CustomToggleElementPreview]);
        rows.push(vec![CustomBack, CustomPreview, CustomSave]);
        rows
    }

    fn element_card_rows(
        &self,
        rows: &mut Vec<Vec<Control>>,
        element: &WidgetElement,
        card: Option<usize>,
        has_actions: bool,
    ) {
        let field = |control: Control| card.map_or(control, |index| control.in_element_card(index));
        let kind = field(CustomElementType);
        rows.push(vec![kind]);
        self.append_picker_options(rows, kind);
        match element {
            WidgetElement::Label { .. } => rows.push(vec![field(CustomElementText)]),
            WidgetElement::Counter { .. } | WidgetElement::Progress { .. } => {
                rows.push(vec![field(CustomElementSource), field(CustomElementField)]);
                rows.push(vec![field(CustomElementCaption)]);
                if matches!(element, WidgetElement::Progress { .. }) {
                    rows.push(vec![field(CustomElementMax)]);
                }
            }
            WidgetElement::Button { .. } => {
                if has_actions {
                    let action = field(CustomElementAction);
                    rows.push(vec![action]);
                    self.append_picker_options(rows, action);
                }
                rows.push(vec![field(CustomElementActionId)]);
            }
            WidgetElement::Status => {}
        }
        rows.push(vec![
            field(CustomElementEarlier),
            field(CustomElementLater),
            field(CustomElementRemove),
        ]);
    }

    pub(super) fn element_label(&self, control: Control) -> Option<String> {
        let draft = self.custom.draft.as_ref()?;
        let card = control.element_card_index();
        let element = || draft.elements.get(card.or(draft.editing_element)?);
        Some(match control.element_base() {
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
            ToggleAllWidgetElements => if draft.show_all_elements {
                "Show selected element"
            } else {
                "Show all elements"
            }
            .into(),
            CustomElementPosition if card.is_some() => format!("Element {}", card? + 1),
            CustomElementPosition => format!(
                "{} · {} of {}",
                draft.selected_element()?.kind(),
                draft.editing_element? + 1,
                draft.elements.len()
            ),
            CustomElementType => format!("Element type · {}", element()?.kind()),
            ChooseWidgetElementKind(kind) => kind.label().into(),
            CustomElementPrev => "Previous element".into(),
            CustomElementNext => "Next element".into(),
            CustomElementEarlier => "Move up".into(),
            CustomElementLater => "Move down".into(),
            CustomElementRemove => "Remove element".into(),
            CustomElementAction => {
                let WidgetElement::Button { action } = &element()?.element else {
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
        let card = control.element_card_index();
        let index = card.or(draft.editing_element).unwrap_or_default();
        let selected = draft.elements.get(index);
        let is_elements = self.widget_editor_page() == Some(CustomElements);
        if card.is_some() && (!is_elements || !draft.show_all_elements || selected.is_none()) {
            return Some(false);
        }
        let base = control.element_base();
        if card.is_none() && draft.show_all_elements && base.in_element_card(0) != base {
            return Some(false);
        }
        Some(match base {
            CustomElementPosition => false,
            CustomElementAddLabel
            | CustomElementAddStatus
            | CustomElementAddCounter
            | CustomElementAddProgress
            | CustomElementAddButton => is_elements,
            ToggleAllWidgetElements => is_elements && draft.elements.len() > 1,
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
            CustomElementType => is_elements && selected.is_some(),
            ChooseWidgetElementKind(_) => self.picker_trigger() == control.picker(),
            CustomElementActionId | CustomElementAction => {
                is_elements
                    && selected
                        .is_some_and(|entry| matches!(entry.element, WidgetElement::Button { .. }))
                    && (base == CustomElementActionId || !draft.available_actions().is_empty())
            }
            ChooseWidgetElementAction(action) => {
                self.picker_trigger() == control.picker()
                    && action < draft.available_actions().len()
            }
            CustomElementPrev | CustomElementEarlier => is_elements && index > 0,
            CustomElementNext | CustomElementLater => {
                is_elements && index + 1 < draft.elements.len()
            }
            CustomElementRemove => is_elements && selected.is_some(),
            _ => return None,
        })
    }

    pub(super) fn element_value(&self, control: Control) -> Option<&str> {
        let draft = self.custom.draft.as_ref()?;
        let index = control.element_card_index().or(draft.editing_element)?;
        let selected = draft.elements.get(index)?;
        let field = selected.element.value_field();
        Some(match control.element_base() {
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
        let draft = self.custom.draft.as_mut()?;
        let index = self.focus.element_card_index().or(draft.editing_element)?;
        let selected = draft.elements.get_mut(index)?;
        Some(match self.focus.element_base() {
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
        let base = control.element_base();
        if matches!(
            base,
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
            self.focus = if draft.show_all_elements {
                element_edit_focus(draft)
            } else {
                focus
            };
            self.select_all = is_text_field(self.focus);
            self.custom.clear_preview();
            return true;
        }
        let index = control
            .element_card_index()
            .or(draft.editing_element)
            .unwrap_or_default();
        match base {
            ToggleAllWidgetElements => {
                draft.show_all_elements = !draft.show_all_elements;
            }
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
                    .elements
                    .get_mut(index)
                    .is_some_and(|entry| entry.change_kind(kind));
                if changed {
                    self.custom.clear_preview();
                }
                self.finish_picker_choice(control.picker().expect("element type picker"));
            }
            CustomElementPrev | CustomElementNext => {
                draft.editing_element = Some(if control == CustomElementPrev {
                    index - 1
                } else {
                    index + 1
                });
                if draft.show_all_elements {
                    let focus = element_edit_focus(draft);
                    self.set_focus(focus);
                } else if !self.enabled(control) {
                    self.focus = if control == CustomElementPrev {
                        CustomElementNext
                    } else {
                        CustomElementPrev
                    };
                }
            }
            CustomElementEarlier | CustomElementLater => {
                let next = if base == CustomElementEarlier {
                    index - 1
                } else {
                    index + 1
                };
                draft.elements.swap(index, next);
                let after_move = |target| {
                    if target == index {
                        next
                    } else if target == next {
                        index
                    } else {
                        target
                    }
                };
                draft.editing_element = draft.editing_element.map(after_move);
                draft.element_target = draft.element_target.map(after_move);
                let desired = if (base == CustomElementEarlier && next > 0)
                    || (base == CustomElementLater && next + 1 < draft.elements.len())
                {
                    base
                } else if base == CustomElementEarlier {
                    CustomElementLater
                } else {
                    CustomElementEarlier
                };
                self.focus = if draft.show_all_elements {
                    desired.in_element_card(next)
                } else {
                    desired
                };
                self.custom.clear_preview();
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
            ChooseWidgetElementAction(action_index) => {
                let selected = draft.available_actions().into_iter().nth(action_index);
                if let Some(selected) = selected
                    && let Some(entry) = draft.elements.get_mut(index)
                    && let WidgetElement::Button { action } = &mut entry.element
                {
                    *action = selected.id;
                    self.custom.clear_preview();
                }
                self.finish_picker_choice(control.picker().expect("element action picker"));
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
    let control = match draft.selected_element().map(|entry| entry.element_kind()) {
        Some(WidgetElementKind::Label) => CustomElementText,
        Some(WidgetElementKind::Counter | WidgetElementKind::Progress) => CustomElementField,
        Some(WidgetElementKind::Button) => CustomElementActionId,
        Some(WidgetElementKind::Status) => CustomElementType,
        None => CustomElementAddLabel,
    };
    if draft.show_all_elements
        && let Some(index) = draft.editing_element
    {
        control.in_element_card(index)
    } else {
        control
    }
}
