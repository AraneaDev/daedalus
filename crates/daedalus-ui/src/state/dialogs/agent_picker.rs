use crate::state::AgentPreset;
use daedalus_proto::{Assignment, PaneId, WorkspaceId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentPickerChoice {
    Preset(AgentPreset),
    Custom,
    Program(Assignment),
    Saved(Assignment),
    ReplaceFocused {
        pane: PaneId,
        navigation: u64,
        name: String,
    },
}

impl AgentPickerChoice {
    pub fn label(&self) -> String {
        match self {
            Self::Preset(preset) => preset.label().into(),
            Self::Custom => "Custom command".into(),
            Self::Program(assignment) => assignment.name.clone(),
            Self::Saved(assignment) => format!("{} · Saved", assignment.name),
            Self::ReplaceFocused { name, .. } => format!("Replace focused terminal · {name}"),
        }
    }
}

/// State of the interactive Agent picker modal (`Ctrl+Shift+P`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerState {
    pub open: bool,
    pub selected_index: usize,
    pub target: Option<(daedalus_proto::WorkspaceId, Option<daedalus_proto::PaneId>)>,
    session: u64,
    choices: Vec<AgentPickerChoice>,
}

impl Default for PickerState {
    fn default() -> Self {
        Self {
            open: false,
            selected_index: 0,
            target: None,
            session: 0,
            choices: AgentPreset::ALL
                .into_iter()
                .map(AgentPickerChoice::Preset)
                .collect(),
        }
    }
}

impl PickerState {
    pub fn choice_count(&self) -> usize {
        self.choices.len()
    }

    pub fn choices(&self) -> &[AgentPickerChoice] {
        &self.choices
    }

    pub fn is_custom_choice(&self, index: usize) -> bool {
        matches!(self.choices.get(index), Some(AgentPickerChoice::Custom))
    }

    pub fn option_label(&self, index: usize) -> String {
        self.choices
            .get(index)
            .map(AgentPickerChoice::label)
            .unwrap_or_default()
    }

    pub(in crate::state) fn set_target(&mut self, target: Option<(WorkspaceId, Option<PaneId>)>) {
        self.target = target;
        self.choices.truncate(AgentPreset::ALL.len());
        if target.is_some() {
            self.choices.push(AgentPickerChoice::Custom);
        }
    }

    pub fn set_saved_agents(&mut self, assignments: Vec<Assignment>) {
        self.set_target(self.target);
        if self.target.is_some() {
            self.choices
                .extend(assignments.into_iter().map(AgentPickerChoice::Saved));
        }
    }

    pub fn add_programs(&mut self, programs: Vec<Assignment>) {
        self.choices
            .extend(programs.into_iter().map(AgentPickerChoice::Program));
    }

    pub fn offer_focused_replacement(&mut self, pane: PaneId, navigation: u64, name: String) {
        self.choices.insert(
            0,
            AgentPickerChoice::ReplaceFocused {
                pane,
                navigation,
                name,
            },
        );
        self.selected_index += 1;
    }

    pub fn open_with(&mut self, preset: AgentPreset) {
        self.session = self.session.wrapping_add(1);
        self.open = true;
        self.selected_index = AgentPreset::ALL
            .iter()
            .position(|&p| p == preset)
            .unwrap_or(0);
    }

    pub fn session(&self) -> u64 {
        self.session
    }

    pub fn close(&mut self) {
        self.open = false;
        self.set_target(None);
        self.selected_index = self.selected_index.min(self.choice_count() - 1);
    }

    pub fn move_up(&mut self) {
        let len = self.choice_count();
        self.selected_index = if self.selected_index == 0 {
            len - 1
        } else {
            self.selected_index - 1
        };
    }

    pub fn move_down(&mut self) {
        self.selected_index = (self.selected_index + 1) % self.choice_count();
    }

    #[cfg(test)]
    pub fn selected_preset(&self) -> AgentPreset {
        AgentPreset::ALL[self.selected_index % AgentPreset::ALL.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_state_wraps_around_and_presets_match_spec() {
        let mut picker = PickerState::default();
        assert!(!picker.open);
        assert_eq!(picker.selected_preset(), AgentPreset::Agy);

        picker.open_with(AgentPreset::ALL[0]);
        assert!(picker.open);

        // Wrap up from 0 -> Shell (index 3)
        picker.move_up();
        assert_eq!(picker.selected_index, 3);
        assert_eq!(picker.selected_preset(), AgentPreset::Shell);
        assert_eq!(picker.selected_preset().command(), None);

        // Wrap down from 3 -> Agy (index 0)
        picker.move_down();
        assert_eq!(picker.selected_index, 0);
        assert_eq!(picker.selected_preset(), AgentPreset::Agy);
        assert_eq!(
            picker.selected_preset().command(),
            Some(vec!["agy".to_string()])
        );

        picker.move_down();
        assert_eq!(picker.selected_preset(), AgentPreset::Claude);
        assert_eq!(picker.selected_preset().short_name(), "claude");
        assert_eq!(picker.selected_preset().label(), "C · claude — Claude Code");

        assert_eq!(
            AgentPreset::from_cli_name("CODEX"),
            Some(AgentPreset::Codex)
        );
        assert_eq!(AgentPreset::from_cli_name("unknown"), None);
    }
}
