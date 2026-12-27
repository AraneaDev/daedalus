use super::{GlobalCommand, SessionAction, WorkspaceLaunchAction};
use crate::state::remove_last_grapheme;
use daedalus_proto::{CustomAction, PaneId, WorkspaceId};

const DRAFT_BYTES: usize = 4096;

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
    pub inbox_sign_in_cancelled: bool,
    pub inbox_password: Option<daedalus_proto::rpc::InboxCredential>,
    pub inbox_selection_removed: bool,
    pub query: String,
    pub query_focused: bool,
    pub recovery: Option<daedalus_proto::actions_v2::RecoveryState>,
    pub commands: Vec<GlobalCommand>,
    pub manifest_actions: Vec<CustomAction>,
    pub context: (Option<WorkspaceId>, Option<PaneId>),
    pub workspace_launch_origin: Option<(WorkspaceId, WorkspaceLaunchAction)>,
    session: u64,
    edit_rejected: bool,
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
        if let Some(error) = self.machine_input_error()
            && let Some([SessionAction::Machine { label, .. }]) =
                self.session_actions.as_deref_mut()
        {
            error.clone_into(label);
        }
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
        self.inbox_password = None;
        self.inbox_sign_in_cancelled = false;
        self.query.clear();
        self.edit_rejected = false;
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

    pub fn is_plugins(&self) -> bool {
        matches!(
            self.session_actions.as_deref(),
            Some([SessionAction::Plugin { .. }, ..])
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
                    choice: super::FileChoice::ReviewCommit
                        | super::FileChoice::ReviewMachineCommit,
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
        self.inbox_password = None;
        self.inbox_sign_in_cancelled = false;
        self.query.clear();
        self.edit_rejected = false;
        self.commands.clear();
        self.manifest_actions.clear();
        self.context = (None, None);
        self.workspace_launch_origin = None;
    }

    pub fn commit_message(&self) -> Result<&str, &'static str> {
        if self.edit_rejected || self.query.len() > DRAFT_BYTES {
            Err("Edit rejected · Keep the message within 4096 UTF-8 bytes")
        } else if self.query.contains('\0') {
            Err("Remove NUL characters from the commit message")
        } else if self.query.trim().is_empty() {
            Err("Enter a nonblank message to continue")
        } else {
            Ok(self.query.trim())
        }
    }

    fn is_machine_field(&self) -> bool {
        use super::MachineChoice;
        matches!(
            self.session_actions.as_deref(),
            Some([SessionAction::Machine {
                choice: MachineChoice::Name
                    | MachineChoice::SaveName(_)
                    | MachineChoice::Endpoint(_)
                    | MachineChoice::Save { .. }
                    | MachineChoice::SaveTokenVariable(_),
                ..
            }])
        )
    }

    pub fn machine_input_error(&self) -> Option<&'static str> {
        (self.is_machine_field() && (self.edit_rejected || self.query.len() > DRAFT_BYTES))
            .then_some("Edit rejected · Keep this field within 4096 UTF-8 bytes")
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
        if self.inbox_password.is_some() {
            return;
        }
        self.inbox_selection_removed = false;
        self.edit_rejected = false;
        if self.is_commit_message() || self.is_machine_field() {
            if query.len() > DRAFT_BYTES {
                self.edit_rejected = true;
            } else {
                self.query = query;
            }
        } else {
            self.query = query.chars().take(self.query_limit()).collect();
        }
        self.finish_query_edit();
    }

    fn finish_query_edit(&mut self) {
        self.query_focused = true;
        self.selected_index = 0;
        if self.is_commit_message() {
            let error = self.commit_message().err();
            if let Some([SessionAction::Files { label, choice }, ..]) =
                self.session_actions.as_deref_mut()
            {
                error
                    .unwrap_or(if *choice == super::FileChoice::ReviewMachineCommit {
                        "Review machine commit"
                    } else {
                        "Review included files"
                    })
                    .clone_into(label);
            }
        }
    }

    pub fn edit_query(&mut self, append: Option<&str>) {
        if self.inbox_password.is_some() {
            return;
        }
        self.inbox_selection_removed = false;
        if self.edit_rejected && append == Some("") && self.is_machine_field() {
            return;
        }
        self.edit_rejected = false;
        match append {
            Some(text) if self.is_commit_message() || self.is_machine_field() => {
                // A prefix can be a valid but different SSH destination. Reject the entire edit.
                if text.len() > DRAFT_BYTES.saturating_sub(self.query.len()) {
                    self.edit_rejected = true;
                } else {
                    self.query.push_str(text);
                }
            }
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
        self.finish_query_edit();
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
    fn ordinary_palette_queries_still_stop_at_240_characters() {
        let mut palette = ActionPaletteState::default();
        palette.set_query("界".repeat(241));
        palette.edit_query(Some("a"));
        assert_eq!(palette.query, "界".repeat(240));
    }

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
