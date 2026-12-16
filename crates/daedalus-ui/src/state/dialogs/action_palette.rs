use super::{GlobalCommand, SessionAction, WorkspaceLaunchAction};
use crate::state::remove_last_grapheme;
use daedalus_proto::{CustomAction, PaneId, WorkspaceId};

#[derive(Debug, Clone, Default)]
pub struct ActionPaletteState {
    pub open: bool,
    pub selected_index: usize,
    pub image_upload: Option<std::sync::Arc<super::ImageUpload>>,
    pub machine_picker: Option<super::MachinePicker>,
    pub task_picker: Option<crate::state::tasks::TaskPicker>,
    pub session_actions: Option<Vec<SessionAction>>,
    pub global: bool,
    pub inbox: bool,
    pub inbox_selection_removed: bool,
    pub query: String,
    pub query_focused: bool,
    pub recovery: Option<daedalus_proto::actions_v2::RecoveryState>,
    pub commands: Vec<GlobalCommand>,
    pub manifest_actions: Vec<CustomAction>,
    pub context: (Option<WorkspaceId>, Option<PaneId>),
    pub workspace_launch_origin: Option<(WorkspaceId, WorkspaceLaunchAction)>,
    session: u64,
}

impl ActionPaletteState {
    pub fn has_query(&self) -> bool {
        self.global
            || self.task_picker.is_some()
            || self.machine_picker.is_some()
            || self.is_commit_message()
    }

    pub(in crate::state) fn filter_session_choices(&mut self) {
        let (choices, search) = if let Some(picker) = &self.task_picker {
            (&picker.choices, picker.prompt.is_none())
        } else if let Some(picker) = &self.machine_picker {
            (&picker.choices, picker.search)
        } else {
            return;
        };
        let query = self.query.to_lowercase();
        self.session_actions = Some(
            choices
                .iter()
                .filter(|row| !search || row.label().to_lowercase().contains(&query))
                .cloned()
                .collect(),
        );
    }

    pub fn is_terminal_actions_picker(&self) -> bool {
        matches!(
            self.session_actions
                .as_deref()
                .and_then(|actions| actions.first()),
            Some(SessionAction::Terminal { .. })
        )
    }

    pub fn open(&mut self) {
        self.session = self.session.wrapping_add(1);
        self.open = true;
        self.selected_index = 0;
        self.recovery = None;
        self.image_upload = None;
        self.machine_picker = None;
        self.task_picker = None;
        self.session_actions = None;
        self.global = false;
        self.inbox_selection_removed = false;
        self.inbox = false;
        self.query.clear();
        self.query_focused = true;
        self.commands.clear();
        self.manifest_actions.clear();
        self.context = (None, None);
        self.workspace_launch_origin = None;
    }

    pub fn session(&self) -> u64 {
        self.session
    }

    pub fn is_saved_runner_picker(&self) -> bool {
        matches!(
            self.session_actions
                .as_deref()
                .and_then(|actions| actions.first()),
            Some(SessionAction::RunSavedRunner { .. })
        )
    }

    pub fn is_workspace_actions_picker(&self) -> bool {
        matches!(
            self.session_actions
                .as_deref()
                .and_then(|actions| actions.first()),
            Some(SessionAction::Workspace { .. })
        )
    }

    pub fn is_replace_agent_picker(&self) -> bool {
        matches!(
            self.session_actions
                .as_deref()
                .and_then(|actions| actions.first()),
            Some(SessionAction::ReplaceAgent { .. })
        )
    }

    pub fn is_automation(&self) -> bool {
        matches!(
            self.session_actions.as_deref(),
            Some([SessionAction::Automation { .. }, ..])
        )
    }

    pub fn is_recovery(&self) -> bool {
        matches!(
            self.session_actions.as_deref(),
            Some([SessionAction::Recovery { .. }, ..])
        )
    }

    pub fn is_commit_message(&self) -> bool {
        matches!(
            self.session_actions.as_deref(),
            Some([
                SessionAction::Files {
                    choice: super::FileChoice::ReviewCommit,
                    ..
                },
                ..
            ])
        )
    }

    pub fn is_files(&self) -> bool {
        matches!(
            self.session_actions.as_deref(),
            Some([SessionAction::Files { .. }, ..])
        )
    }

    pub fn is_workspace_activity(&self) -> bool {
        matches!(
            self.session_actions
                .as_deref()
                .and_then(|actions| actions.first()),
            Some(SessionAction::WorkspaceActivity { .. })
        )
    }

    pub fn close(&mut self) {
        self.open = false;
        self.recovery = None;
        self.image_upload = None;
        self.machine_picker = None;
        self.task_picker = None;
        self.session_actions = None;
        self.global = false;
        self.inbox_selection_removed = false;
        self.inbox = false;
        self.query.clear();
        self.commands.clear();
        self.manifest_actions.clear();
        self.context = (None, None);
        self.workspace_launch_origin = None;
    }

    fn query_limit(&self) -> usize {
        if let Some(SessionAction::Machine {
            choice: super::MachineChoice::Launcher(action),
            ..
        }) = self
            .session_actions
            .as_ref()
            .and_then(|actions| actions.first())
            && matches!(action.as_ref(), super::LauncherChoice::ReviewInput(_))
        {
            return 16_384;
        }
        if matches!(
            self.task_picker.as_ref().and_then(|picker| picker.prompt),
            Some(crate::state::tasks::TaskPrompt::Labels(..))
        ) {
            // Reserve one extra character so an oversized paste cannot silently save a prefix.
            crate::state::tasks::LABEL_INPUT_LIMIT + 1
        } else {
            240
        }
    }

    pub fn set_query(&mut self, query: String) {
        self.inbox_selection_removed = false;
        self.query = query.chars().take(self.query_limit()).collect();
        self.query_focused = true;
        self.selected_index = 0;
    }

    pub fn edit_query(&mut self, append: Option<&str>) {
        self.inbox_selection_removed = false;
        match append {
            Some(text) => self.query.extend(
                text.chars().take(
                    self.query_limit()
                        .saturating_sub(self.query.chars().count()),
                ),
            ),
            None => {
                remove_last_grapheme(&mut self.query);
            }
        }
        self.query_focused = true;
        self.selected_index = 0;
    }

    /// Selects `action` in the session choices, returning its index when it is listed.
    pub fn select_session(&mut self, action: &SessionAction) -> Option<usize> {
        let index = self
            .session_actions
            .as_ref()?
            .iter()
            .position(|choice| choice == action)?;
        self.selected_index = index;
        Some(index)
    }

    /// Selects `command` in the global command list and moves focus off the query.
    pub fn select_global(&mut self, command: &GlobalCommand) -> Option<usize> {
        let index = self.commands.iter().position(|choice| choice == command)?;
        self.inbox_selection_removed = false;
        self.selected_index = index;
        self.query_focused = false;
        Some(index)
    }

    /// Selects `action` in the manifest actions, returning its index when it is listed.
    pub fn select_manifest(&mut self, action: &CustomAction) -> Option<usize> {
        let index = self
            .manifest_actions
            .iter()
            .position(|choice| choice == action)?;
        self.selected_index = index;
        Some(index)
    }

    pub fn move_up(&mut self, len: usize) {
        self.inbox_selection_removed = false;
        self.selected_index = if len == 0 {
            0
        } else if self.selected_index == 0 {
            len - 1
        } else {
            (self.selected_index - 1).min(len - 1)
        };
    }

    pub fn move_down(&mut self, len: usize) {
        self.inbox_selection_removed = false;
        self.selected_index = if len == 0 {
            0
        } else {
            (self.selected_index + 1) % len
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_palette_wraps_for_nonempty_and_empty_workspaces() {
        let mut palette = ActionPaletteState::default();
        palette.open();
        palette.move_up(32);
        assert_eq!(palette.selected_index, 31);
        palette.move_down(32);
        assert_eq!(palette.selected_index, 0);
        palette.move_up(0);
        palette.move_down(0);
        assert_eq!(palette.selected_index, 0);
        palette.close();
        assert!(!palette.open);
    }
}
