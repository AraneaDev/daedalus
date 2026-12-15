use super::{Control, Page, PaneWidgetPreset, PresetExecutable, SettingsDialog};
use crate::agent_preset::AgentPreset;
use daedalus_proto::workbench::{CommandOutput, WidgetElement};
use daedalus_proto::{AgentState, PaneRole, StatusLevel};

const PANE_WIDGET_CHOICES: [Option<bool>; 3] = [None, Some(true), Some(false)];

const AGENT_STATES: [AgentState; 4] = [
    AgentState::Idle,
    AgentState::Thinking,
    AgentState::WaitingForApproval,
    AgentState::Error,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WidgetOutputChoice {
    ExitStatus,
    Text,
    Json,
    WidgetResult,
}

impl WidgetOutputChoice {
    const ALL: [Self; 4] = [Self::ExitStatus, Self::Text, Self::Json, Self::WidgetResult];

    pub(super) fn from_output(output: &CommandOutput) -> Self {
        match output {
            CommandOutput::ExitStatus => Self::ExitStatus,
            CommandOutput::Text { .. } => Self::Text,
            CommandOutput::Json => Self::Json,
            CommandOutput::WidgetResult => Self::WidgetResult,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::ExitStatus => "Exit status",
            Self::Text => "Text",
            Self::Json => "JSON",
            Self::WidgetResult => "Widget result",
        }
    }

    pub(super) fn output(self) -> CommandOutput {
        match self {
            Self::ExitStatus => CommandOutput::ExitStatus,
            Self::Text => CommandOutput::Text { contains: None },
            Self::Json => CommandOutput::Json,
            Self::WidgetResult => CommandOutput::WidgetResult,
        }
    }
}

impl Control {
    pub fn picker(self) -> Option<Self> {
        if let Some(index) = self.element_card_index() {
            return self
                .element_base()
                .picker()
                .map(|picker| picker.in_element_card(index));
        }
        Some(match self {
            Self::PanelPreset(panel) | Self::ChoosePanelPreset(panel, _) => {
                Self::PanelPreset(panel)
            }
            Self::PreferenceTheme | Self::ChoosePreferenceTheme(_) => Self::PreferenceTheme,
            Self::PreferenceAgent | Self::ChoosePreferenceAgent(_) => Self::PreferenceAgent,
            Self::Role | Self::ChooseRole(_) => Self::Role,
            Self::LaunchPreset | Self::ChooseLaunchPreset(_) => Self::LaunchPreset,
            Self::CustomTemplate | Self::ChooseWidgetTemplate(_) => Self::CustomTemplate,
            Self::CustomOutput | Self::ChooseWidgetOutput(_) => Self::CustomOutput,
            Self::CustomPrimaryAction | Self::ChooseWidgetAction(_) => Self::CustomPrimaryAction,
            Self::CustomElementTarget | Self::ChooseWidgetElement(_) => Self::CustomElementTarget,
            Self::CustomElementType | Self::ChooseWidgetElementKind(_) => Self::CustomElementType,
            Self::CustomElementAction | Self::ChooseWidgetElementAction(_) => {
                Self::CustomElementAction
            }
            Self::ExecutablePreset | Self::ChooseExecutablePreset(_) => Self::ExecutablePreset,
            Self::PaneWidgetVisibility(role) | Self::ChoosePaneWidgetVisibility(role, _) => {
                Self::PaneWidgetVisibility(role)
            }
            Self::ServicePreset | Self::RunnerPreset => self,
            Self::RunnerDuration | Self::ChooseRunnerDuration(_) => Self::RunnerDuration,
            Self::RunnerWarnings | Self::ChooseRunnerWarnings(_) => Self::RunnerWarnings,
            Self::ChoosePaneWidgetPreset(role, _) => PaneWidgetPreset::trigger(role)?,
            Self::StatusAgentPane | Self::ChooseStatusAgent(_) => Self::StatusAgentPane,
            Self::StatusLevelChoice | Self::ChooseStatusLevel(_) => Self::StatusLevelChoice,
            Self::AgentStateChoice | Self::ChooseAgentState(_) => Self::AgentStateChoice,
            _ => return None,
        })
    }
}

impl SettingsDialog {
    pub(super) fn picker_trigger(&self) -> Option<Control> {
        self.open_picker
            .filter(|control| match control.element_base() {
                Control::PanelPreset(_) => self.is_workspace_page(),
                Control::PreferenceTheme | Control::PreferenceAgent => self.is_preferences_page(),
                Control::Role => {
                    self.page == Page::Assignments
                        || self
                            .terminal_launch
                            .as_ref()
                            .is_some_and(|form| form.can_choose_role())
                }
                Control::LaunchPreset => self
                    .terminal_launch
                    .as_ref()
                    .is_some_and(|form| form.mode.can_choose_role()),
                Control::ExecutablePreset => self.page == Page::Assignments,
                Control::CustomTemplate => self.widget_template_picker_available(),
                Control::CustomOutput | Control::CustomPrimaryAction => {
                    self.widget_editor_page() == Some(Control::CustomEditorDefinition)
                }
                Control::CustomElementTarget
                | Control::CustomElementType
                | Control::CustomElementAction => {
                    self.widget_editor_page() == Some(Control::CustomElements)
                }
                Control::PaneWidgetVisibility(_)
                | Control::ServicePreset
                | Control::RunnerPreset
                | Control::RunnerDuration
                | Control::RunnerWarnings => self.is_pane_widgets_page(),
                _ => self.is_status_page(),
            })
    }

    pub(super) fn dismiss_picker_outside(&mut self, control: Control) {
        if self.open_picker.is_some() && self.open_picker != control.picker() {
            self.open_picker = None;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub(super) fn append_picker_options(&self, rows: &mut Vec<Vec<Control>>, trigger: Control) {
        if self.picker_trigger() == Some(trigger) {
            rows.extend(
                self.picker_options(trigger)
                    .into_iter()
                    .map(|option| vec![option]),
            );
        }
    }

    pub(super) fn toggle_picker(&mut self, control: Control) {
        self.open_picker = (self.open_picker != Some(control)).then_some(control);
        self.revision = self.revision.wrapping_add(1);
    }

    fn picker_options(&self, trigger: Control) -> Vec<Control> {
        if let Some(index) = trigger.element_card_index() {
            return self
                .picker_options(trigger.element_base())
                .into_iter()
                .map(|control| control.in_element_card(index))
                .collect();
        }
        match trigger {
            Control::PanelPreset(panel) => std::iter::once(None)
                .chain((0..self.panel_presets().len()).map(Some))
                .map(|index| Control::ChoosePanelPreset(panel, index))
                .collect(),
            Control::PreferenceTheme => super::preferences::preference_theme_choices().collect(),
            Control::PreferenceAgent => [
                AgentPreset::Shell,
                AgentPreset::Codex,
                AgentPreset::Claude,
                AgentPreset::Agy,
            ]
            .into_iter()
            .map(Control::ChoosePreferenceAgent)
            .collect(),
            Control::CustomTemplate => std::iter::once(None)
                .chain(
                    self.custom
                        .widget_template_options()
                        .enumerate()
                        .map(|(index, _)| Some(index)),
                )
                .map(Control::ChooseWidgetTemplate)
                .collect(),
            Control::CustomOutput => WidgetOutputChoice::ALL
                .into_iter()
                .map(Control::ChooseWidgetOutput)
                .collect(),
            Control::CustomPrimaryAction => {
                let action_count = self
                    .custom
                    .draft
                    .as_ref()
                    .map_or(0, |draft| draft.available_actions().len());
                std::iter::once(None)
                    .chain((0..action_count).map(Some))
                    .map(Control::ChooseWidgetAction)
                    .collect()
            }
            Control::CustomElementTarget => (0..self
                .custom
                .draft
                .as_ref()
                .map_or(0, |draft| draft.elements.len()))
                .map(Control::ChooseWidgetElement)
                .collect(),
            Control::CustomElementType => super::WidgetElementKind::ALL
                .into_iter()
                .map(Control::ChooseWidgetElementKind)
                .collect(),
            Control::CustomElementAction => (0..self
                .custom
                .draft
                .as_ref()
                .map_or(0, |draft| draft.available_actions().len()))
                .map(Control::ChooseWidgetElementAction)
                .collect(),
            Control::LaunchPreset => self
                .terminal_launch
                .iter()
                .flat_map(|form| form.preset_options())
                .collect(),
            Control::Role => [PaneRole::Agent, PaneRole::Service, PaneRole::Runner]
                .into_iter()
                .map(Control::ChooseRole)
                .collect(),
            Control::ExecutablePreset => PresetExecutable::ALL
                .into_iter()
                .map(Control::ChooseExecutablePreset)
                .collect(),
            Control::PaneWidgetVisibility(role) => PANE_WIDGET_CHOICES
                .into_iter()
                .map(|value| Control::ChoosePaneWidgetVisibility(role, value))
                .collect(),
            Control::RunnerDuration => PANE_WIDGET_CHOICES
                .into_iter()
                .map(Control::ChooseRunnerDuration)
                .collect(),
            Control::RunnerWarnings => PANE_WIDGET_CHOICES
                .into_iter()
                .map(Control::ChooseRunnerWarnings)
                .collect(),
            Control::ServicePreset | Control::RunnerPreset => {
                let role = if trigger == Control::ServicePreset {
                    PaneRole::Service
                } else {
                    PaneRole::Runner
                };
                PaneWidgetPreset::choices(role)
                    .iter()
                    .copied()
                    .map(|preset| Control::ChoosePaneWidgetPreset(role, preset))
                    .collect()
            }
            Control::StatusAgentPane => (0..self.status.agents.len())
                .map(Control::ChooseStatusAgent)
                .collect(),
            Control::StatusLevelChoice => StatusLevel::ALL
                .into_iter()
                .map(Control::ChooseStatusLevel)
                .collect(),
            Control::AgentStateChoice => AGENT_STATES
                .into_iter()
                .map(Control::ChooseAgentState)
                .collect(),
            _ => Vec::new(),
        }
    }

    pub(super) fn focus_picker_option(&mut self, down: bool) {
        let Some(trigger) = self.picker_trigger() else {
            return;
        };
        let choices = self.picker_options(trigger);
        let index = match choices.iter().position(|&choice| choice == self.focus) {
            Some(index) if down => (index + 1).min(choices.len() - 1),
            Some(index) => index.saturating_sub(1),
            None => choices
                .iter()
                .position(|&choice| self.picker_option_selected(choice) == Some(true))
                .unwrap_or(0),
        };
        if let Some(&choice) = choices.get(index) {
            self.set_focus(choice);
        }
    }

    pub fn picker_expanded(&self, control: Control) -> Option<bool> {
        if control == Control::TerminalLaunchAdvanced {
            return self.terminal_launch.as_ref().map(|form| form.advanced);
        }
        if control == Control::TogglePresetList {
            return Some(self.assignments.expanded());
        }
        (control.picker() == Some(control)).then(|| self.picker_trigger() == Some(control))
    }

    pub fn picker_option_selected(&self, control: Control) -> Option<bool> {
        let panel = &self.status;
        let current_element = |draft: &crate::widget_editor::WidgetDraft| {
            control.element_card_index().or(draft.editing_element)
        };
        Some(match control.element_base() {
            Control::ChoosePanelPreset(panel, index) => {
                self.workspace_draft.panels[panel as usize].as_deref()
                    == index
                        .and_then(|i| self.panel_presets().get(i))
                        .map(|a| a.id.as_str())
            }
            Control::ChoosePreferenceTheme(theme) => self.profile_preferences.theme == theme,
            Control::ChoosePreferenceAgent(preset) => self.profile_preferences.agent == preset,
            Control::ChooseLaunchPreset(preset) => self.terminal_launch.as_ref()?.preset == preset,
            Control::ChooseRole(role) => self.terminal_launch.as_ref().map_or_else(
                || self.assignments.selected_role() == Some(role),
                |form| form.mode.role() == role,
            ),
            Control::ChooseWidgetTemplate(index) => match index {
                Some(index) => self
                    .custom
                    .widget_template_options()
                    .nth(index)
                    .is_some_and(|template| {
                        self.custom.selected_widget_template_id() == Some(template.id.as_str())
                    }),
                None => self.custom.selected_widget_template_id().is_none(),
            },
            Control::ChooseWidgetOutput(choice) => self
                .custom
                .draft
                .as_ref()
                .is_some_and(|draft| WidgetOutputChoice::from_output(&draft.output) == choice),
            Control::ChooseWidgetElement(index) => self
                .custom
                .draft
                .as_ref()
                .is_some_and(|draft| draft.element_target == Some(index)),
            Control::ChooseWidgetElementKind(kind) => self
                .custom
                .draft
                .as_ref()
                .and_then(|draft| draft.elements.get(current_element(draft)?))
                .is_some_and(|element| element.element_kind() == kind),
            Control::ChooseWidgetElementAction(index) => {
                self.custom.draft.as_ref().is_some_and(|draft| {
                    let Some(WidgetElement::Button { action }) = current_element(draft)
                        .and_then(|index| draft.elements.get(index))
                        .map(|entry| &entry.element)
                    else {
                        return false;
                    };
                    draft
                        .available_actions()
                        .get(index)
                        .is_some_and(|candidate| candidate.id == *action)
                })
            }
            Control::ChooseWidgetAction(index) => self.custom.draft.as_ref().is_some_and(|draft| {
                let current = draft.definition.display.primary_action.as_deref();
                if let Some(index) = index {
                    draft
                        .available_actions()
                        .get(index)
                        .is_some_and(|action| Some(action.id.as_str()) == current)
                } else {
                    current.is_none()
                }
            }),
            Control::ChooseExecutablePreset(preset) => self.selected_executable_preset() == preset,
            Control::ChoosePaneWidgetVisibility(role, value) => {
                self.pane_widget_visibility(role) == value
            }
            Control::ChoosePaneWidgetPreset(role, preset) => {
                self.selected_pane_widget_preset(role) == Some(preset)
            }
            Control::ChooseRunnerDuration(value) => self.widgets.runner.show_duration == value,
            Control::ChooseRunnerWarnings(value) => self.widgets.runner.show_warnings == value,
            Control::ChooseStatusAgent(index) => panel
                .agents
                .get(index)
                .is_some_and(|(id, _, _)| panel.agent.is_some_and(|(selected, _)| selected == *id)),
            Control::ChooseStatusLevel(level) => panel.level == level,
            Control::ChooseAgentState(state) => {
                panel.agent.is_some_and(|(_, selected)| selected == state)
            }
            _ => return None,
        })
    }

    pub(super) fn finish_picker_choice(&mut self, trigger: Control) {
        self.open_picker = None;
        self.focus = trigger;
        self.revision = self.revision.wrapping_add(1);
    }
}
