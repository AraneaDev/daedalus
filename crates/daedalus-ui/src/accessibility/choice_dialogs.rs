use super::{PICKER, bounds, named, next_control_group, text_run};
use accesskit::{
    Action, ActionData, ActionRequest, Node, NodeId, Role, TextPosition, TextSelection, TreeId,
};
use daedalus_proto::{CustomAction, PaneId, PaneRole, WorkspaceId};
use daedalus_ui::input::{UiAction, filter_modal_text};
use daedalus_ui::layout::picker::{
    action_palette_choices_layout, action_palette_layout, choice_picker_layout, picker_item_rect,
};
use daedalus_ui::state::{
    ActiveOverlay, AgentPickerChoice, AppState, GlobalCommand, SessionAction,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Preset(u64, Option<WorkspaceId>, Option<PaneId>),
    Action(u64, Option<WorkspaceId>, Option<PaneId>, bool),
}

impl Scope {
    fn current(state: &AppState) -> Option<Self> {
        match state.active_overlay()? {
            ActiveOverlay::AgentPicker => Some(Self::Preset(
                state.picker.session(),
                state.active_workspace_id,
                state.pane_id_for_role(PaneRole::Agent),
            )),
            ActiveOverlay::ActionPalette => Some(Self::Action(
                state.action_palette.session(),
                state.active_workspace_id,
                state
                    .action_palette
                    .global
                    .then(|| state.focused_pane_id())
                    .flatten(),
                state.action_palette.inbox_password.is_some(),
            )),
            _ => None,
        }
    }
}

enum Choice {
    Agent(AgentPickerChoice),
    Action(CustomAction),
    Session(SessionAction),
    Global(GlobalCommand),
}

#[derive(Default)]
pub(super) struct ChoiceControls {
    scope: Option<Scope>,
    rows: Vec<(NodeId, Choice)>,
    list: Option<NodeId>,
    query: Option<(NodeId, NodeId)>,
    close: Option<NodeId>,
}

impl ChoiceControls {
    pub(super) fn append(
        &mut self,
        state: &AppState,
        id: NodeId,
        dialog: &mut Node,
        nodes: &mut Vec<(NodeId, Node)>,
        (width, height, scale): (f32, f32, f32),
        serial: &mut u64,
    ) -> NodeId {
        let scope = Scope::current(state);
        let actions = &state.action_palette.manifest_actions;
        let sessions = state.action_palette.session_actions.as_deref();
        let is_picker = id == PICKER;
        let global = !is_picker && state.action_palette.global;
        let commands = &state.action_palette.commands;
        if let Some(SessionAction::ReplaceAgent { pane, .. }) =
            sessions.and_then(|rows| rows.first())
            && let Some(impact) = state.terminal_replacement_impact(*pane)
        {
            dialog.set_description(impact);
        }
        let on_board = global && daedalus_ui::agent_board::is_visible(state);
        if self.scope != scope {
            self.query = None;
            self.close = Some(next_control_group(serial));
        }
        if !is_picker && state.action_palette.has_query() && self.query.is_none() {
            self.query = Some((next_control_group(serial), next_control_group(serial)));
        }
        let changed = self.scope != scope
            || (is_picker && self.rows.len() != state.picker.choice_count())
            || (!is_picker
                && (self.rows.len() != state.palette_len()
                    || if global {
                        self.rows.iter().zip(commands).any(|((_, choice), command)| {
                            !matches!(choice, Choice::Global(stored) if stored == command)
                        })
                    } else {
                        match sessions {
                        Some(sessions) => self.rows.iter().zip(sessions).any(|((_, choice), action)| {
                            !matches!(choice, Choice::Session(stored) if stored == action)
                        }),
                        None => self.rows.iter().zip(actions).any(|((_, choice), action)| {
                            !matches!(choice, Choice::Action(stored) if stored == action)
                        }),
                    }
                    }));
        if self.list.is_none() || changed {
            self.scope = scope;
            self.rows.clear();
            self.list = Some(next_control_group(serial));
            if is_picker {
                self.rows.extend(
                    state
                        .picker
                        .choices()
                        .iter()
                        .cloned()
                        .map(|choice| (next_control_group(serial), Choice::Agent(choice))),
                );
            } else if global {
                self.rows.extend(
                    commands
                        .iter()
                        .copied()
                        .map(|command| (next_control_group(serial), Choice::Global(command))),
                );
            } else if let Some(sessions) = sessions {
                self.rows.extend(
                    sessions.iter().map(|action| {
                        (next_control_group(serial), Choice::Session(action.clone()))
                    }),
                );
            } else {
                self.rows.extend(
                    actions
                        .iter()
                        .map(|action| (next_control_group(serial), Choice::Action(action.clone()))),
                );
            }
        }
        let selected = if is_picker {
            state.picker.selected_index
        } else {
            state.action_palette.selected_index
        };
        let layout = if is_picker {
            choice_picker_layout(width, height, scale, self.rows.len(), selected, false)
        } else {
            action_palette_choices_layout(width, height, scale, state)
        };
        dialog.set_bounds(bounds(layout.modal));
        if let Some(close_id) = self.close {
            let mut close = named(Role::Button, "Close");
            close.set_bounds(bounds(layout.close()));
            close.add_action(Action::Click);
            dialog.push_child(close_id);
            nodes.push((close_id, close));
        }
        if !is_picker
            && state.action_palette.has_query()
            && let Some((query_id, text_id)) = self.query
        {
            if state.action_palette.inbox_password.is_some() {
                let mut input = named(Role::PasswordInput, "Personal inbox credential");
                if state.action_palette.inbox_sign_in_cancelled {
                    input.set_disabled();
                }
                input.set_bounds(bounds(layout.query()));
                dialog.push_child(query_id);
                nodes.push((query_id, input));
                return query_id;
            }
            let query = state.action_palette.query.as_str();
            let rect = bounds(layout.query());
            let mut run = text_run(query);
            run.set_bounds(rect);
            let position = TextPosition {
                node: text_id,
                character_index: run.character_lengths().len(),
            };
            let mut input = named(
                if state.action_palette.is_commit_message() {
                    Role::TextInput
                } else {
                    Role::SearchInput
                },
                if state.action_palette.is_commit_message() {
                    "Commit message"
                } else if let Some(machine) = &state.action_palette.machine_picker {
                    machine.hint
                } else if let Some(task) = &state.action_palette.task_picker {
                    task.labels().1
                } else if state.action_palette.inbox {
                    "Search agents"
                } else {
                    "Search commands"
                },
            );
            input.set_bounds(rect);
            input.set_value(query);
            input.set_text_selection(TextSelection {
                anchor: position,
                focus: position,
            });
            input.add_action(Action::SetValue);
            input.add_action(Action::Focus);
            input.push_child(text_id);
            dialog.push_child(query_id);
            nodes.push((query_id, input));
            nodes.push((text_id, run));
        }
        if self.rows.is_empty() {
            return self.query.map_or(id, |(query, _)| query);
        }
        let Some(list_id) = self.list else {
            return id;
        };
        let mut list = named(
            Role::Group,
            if is_picker {
                "Agent presets"
            } else if state.action_palette.inbox {
                "Agent inbox"
            } else if let Some(machine) = &state.action_palette.machine_picker {
                machine.title
            } else if global {
                "Commands"
            } else if state.action_palette.is_replace_agent_picker() {
                "Agent choices"
            } else if state.action_palette.is_plugins() {
                "Local plugins"
            } else if state.action_palette.is_automation() {
                "Automation and helpers"
            } else if state.action_palette.is_recovery() {
                "Recovery"
            } else if state.action_palette.is_files() {
                "Files and text previews"
            } else if state.action_palette.is_workspace_activity() {
                "Recent workspace activity"
            } else if state.action_palette.is_saved_runner_picker() {
                "Runner choices"
            } else if state.action_palette.is_workspace_actions_picker() {
                "Workspace actions"
            } else if sessions.is_some() {
                "Workspace sessions"
            } else {
                "Project actions"
            },
        );
        for (index, (node_id, choice)) in self.rows.iter().enumerate() {
            let label = match choice {
                Choice::Agent(choice) => choice.label(),
                Choice::Action(action) => action.label.clone(),
                Choice::Session(action) => action.label(),
                Choice::Global(command) => state.inbox.label(*command),
            };
            // A row executes an action when activated. An item-selection role would also
            // invoke its Click handler when a platform selection API just selects it.
            let activity = match choice {
                Choice::Session(SessionAction::WorkspaceActivity { row, .. }) => Some(row),
                _ => None,
            };
            let read_only = matches!(
                choice,
                Choice::Session(
                    SessionAction::Files {
                        choice: daedalus_ui::state::FileChoice::Notice,
                        ..
                    } | SessionAction::ImageReview { confirm: None, .. }
                        | SessionAction::Task {
                            choice: daedalus_ui::state::tasks::TaskChoice::Output,
                            ..
                        }
                ) | Choice::Session(SessionAction::Automation {
                    choice: daedalus_ui::state::AutomationChoice::Notice,
                    ..
                }) | Choice::Session(SessionAction::Recovery {
                    choice: daedalus_ui::state::RecoveryChoice::Notice,
                    ..
                })
            );
            let enabled = !read_only && activity.is_none_or(|row| row.can_activate());
            let role = match activity {
                _ if read_only => Role::Label,
                Some(daedalus_ui::state::WorkspaceActivityRow::Notice(_)) => Role::Status,
                Some(daedalus_ui::state::WorkspaceActivityRow::Entry {
                    has_terminal: false,
                    ..
                }) => Role::Label,
                _ => Role::Button,
            };
            let mut node = named(role, label);
            if let Choice::Agent(AgentPickerChoice::ReplaceFocused { pane, .. }) = choice
                && let Some(impact) = state.terminal_replacement_impact(*pane)
            {
                node.set_description(impact);
            }
            if role == Role::Button && !enabled {
                node.set_disabled();
            }
            if let Some(action) = activity.and_then(|row| row.action_label()) {
                node.set_description(action);
            }
            if let Choice::Action(action) = choice {
                node.set_description(format!("{} pane", action.target));
                if let Some(shortcut) = &action.shortcut {
                    node.set_keyboard_shortcut(shortcut.as_str());
                }
            }
            if let Choice::Global(command) = choice {
                let group = command.group().label();
                if let Some(description) = command.confirmation_description() {
                    node.set_description(format!("{group}. {description}"));
                } else {
                    node.set_description(group);
                }
                if let Some(shortcut) = command.shortcut(cfg!(target_os = "macos"), on_board) {
                    node.set_keyboard_shortcut(shortcut);
                }
            }
            if enabled {
                node.add_action(Action::Focus);
                node.add_action(Action::Click);
            }
            if let Some(rect) = layout.choice_rect(index) {
                node.set_bounds(bounds(rect));
            }
            list.push_child(*node_id);
            nodes.push((*node_id, node));
        }
        dialog.push_child(list_id);
        nodes.push((list_id, list));
        if !is_picker && state.action_palette.has_query() && state.action_palette.query_focused {
            return self.query.map_or(id, |(query, _)| query);
        }
        self.rows.get(selected).map_or(id, |(node, _)| *node)
    }

    pub(super) fn action(&self, state: &mut AppState, request: &ActionRequest) -> Option<UiAction> {
        if request.target_tree != TreeId::ROOT || Scope::current(state)? != self.scope? {
            return None;
        }
        if self.close == Some(request.target_node) && request.action == Action::Click {
            return Some(match self.scope? {
                Scope::Preset(..) => UiAction::PickerCancel,
                Scope::Action(..) => UiAction::ActionPaletteCancel,
            });
        }
        if state.action_palette.inbox_password.is_some() {
            return None;
        }
        if state.action_palette.has_query()
            && self
                .query
                .is_some_and(|(query, _)| query == request.target_node)
        {
            return match request.action {
                Action::Focus => Some(UiAction::CommandPaletteFocusQuery),
                Action::SetValue => {
                    let Some(ActionData::Value(value)) = &request.data else {
                        return None;
                    };
                    Some(UiAction::CommandPaletteSetQuery(
                        filter_modal_text(value, true).unwrap_or_default(),
                    ))
                }
                _ => None,
            };
        }
        if !matches!(request.action, Action::Focus | Action::Click) {
            return None;
        }
        let (index, (_, choice)) = self
            .rows
            .iter()
            .enumerate()
            .find(|(_, (node_id, _))| *node_id == request.target_node)?;
        let confirm = match choice {
            Choice::Agent(choice) if state.picker.choices().get(index) == Some(choice) => {
                state.picker.selected_index = index;
                UiAction::PickerAdd
            }
            Choice::Session(cached) => {
                state.action_palette.select_session(cached)?;
                UiAction::ActionPaletteConfirm
            }
            Choice::Global(cached) if state.action_palette.global => {
                state.action_palette.select_global(cached)?;
                UiAction::ActionPaletteConfirm
            }
            Choice::Action(cached)
                if !state.action_palette.global
                    && state.action_palette.session_actions.is_none() =>
            {
                if !state.active_actions().contains(cached) {
                    return None;
                }
                state.action_palette.select_manifest(cached)?;
                UiAction::ActionPaletteConfirm
            }
            _ => return None,
        };
        Some(if request.action == Action::Click {
            confirm
        } else {
            UiAction::Ignore
        })
    }
}

#[derive(Default)]
pub(super) struct FailureRecipientControls {
    session: Option<uuid::Uuid>,
    rows: Vec<(NodeId, PaneId)>,
    actions: Option<(NodeId, NodeId)>,
}

impl FailureRecipientControls {
    pub(super) fn append(
        &mut self,
        state: &AppState,
        id: NodeId,
        dialog: &mut Node,
        nodes: &mut Vec<(NodeId, Node)>,
        (width, height, scale): (f32, f32, f32),
        serial: &mut u64,
    ) -> NodeId {
        let Some(choices) = state.failure_recipients() else {
            return id;
        };
        if self.session != Some(choices.session) {
            self.session = Some(choices.session);
            self.rows = choices
                .agents
                .iter()
                .map(|&pane| (next_control_group(serial), pane))
                .collect();
            self.actions = Some((next_control_group(serial), next_control_group(serial)));
        }
        let (modal, visible) =
            action_palette_layout(width, height, scale, choices.agents.len(), choices.selected);
        dialog.set_bounds(bounds(modal));
        for (index, &(node_id, pane)) in self.rows.iter().enumerate() {
            let mut node = named(Role::Button, state.failure_recipient_label(pane));
            node.add_action(Action::Focus);
            node.add_action(Action::Click);
            if visible.contains(&index) {
                node.set_bounds(bounds(picker_item_rect(
                    modal,
                    index - visible.start,
                    scale,
                )));
            }
            dialog.push_child(node_id);
            nodes.push((node_id, node));
        }
        if let Some((send, cancel)) = self.actions {
            for (node_id, label, shortcut) in [
                (send, choices.confirm_label(), "Enter"),
                (cancel, "Cancel", "Esc"),
            ] {
                let mut node = named(Role::Button, label);
                node.set_keyboard_shortcut(shortcut);
                node.add_action(Action::Click);
                dialog.push_child(node_id);
                nodes.push((node_id, node));
            }
        }
        self.rows
            .get(choices.selected)
            .map_or(id, |(node, _)| *node)
    }

    pub(super) fn action(&self, state: &mut AppState, request: &ActionRequest) -> Option<UiAction> {
        let choices = state.failure_recipients()?;
        if request.target_tree != TreeId::ROOT || self.session != Some(choices.session) {
            return None;
        }
        if let Some((send, cancel)) = self.actions
            && request.action == Action::Click
        {
            if request.target_node == send {
                return Some(UiAction::FailureRecipientConfirm);
            }
            if request.target_node == cancel {
                return Some(UiAction::FailureRecipientCancel);
            }
        }
        if !matches!(request.action, Action::Focus | Action::Click) {
            return None;
        }
        let (_, pane) = self
            .rows
            .iter()
            .find(|(node, _)| *node == request.target_node)?;
        let index = choices.agents.iter().position(|agent| agent == pane)?;
        state.select_failure_recipient(index);
        Some(if request.action == Action::Click {
            UiAction::FailureRecipientConfirm
        } else {
            UiAction::Ignore
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inbox_reads_password_does_not_reuse_search_controls() {
        let mut state = AppState::new();
        state.action_palette.open();
        state.action_palette.global = true;
        state.action_palette.inbox = true;
        state.action_palette.query_focused = true;
        let mut controls = ChoiceControls::default();
        let mut serial = 0;
        let mut render = |state: &AppState| {
            controls.append(
                state,
                crate::accessibility::ACTIONS,
                &mut named(Role::Dialog, "Inbox"),
                &mut Vec::new(),
                (440., 360., 1.),
                &mut serial,
            )
        };
        let search = render(&state);
        state.action_palette.inbox_password =
            Some(daedalus_proto::rpc::InboxCredential(String::new()));
        let password = render(&state);
        state.action_palette.inbox_password = None;
        let next = render(&state);
        assert_ne!(password, search);
        assert_ne!(password, next);
        let late = ActionRequest {
            target_node: password,
            target_tree: TreeId::ROOT,
            action: Action::SetValue,
            data: Some(ActionData::Value("delayed".into())),
        };
        assert!(controls.action(&mut state, &late).is_none());
    }

    #[test]
    fn command_palette_query_is_focused_and_has_bounds_inside_its_header() {
        let mut state = AppState::new();
        state.action_palette.open();
        state.action_palette.global = true;
        state.action_palette.commands = state.global_palette_commands();
        let tree = crate::accessibility::tree(&state, 320., 460., 1.);
        let (id, query) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Search commands"))
            .unwrap();
        assert_eq!(tree.focus, *id);
        let rect = query.bounds().expect("query has physical bounds");
        let layout = action_palette_choices_layout(320., 460., 1., &state);
        let first = layout.row(0);
        assert!(rect.width() > 0. && rect.height() > 0.);
        assert!(rect.y0 > f64::from(layout.modal.y) && rect.y1 < f64::from(first.y));
        assert!(query.supports_action(Action::Focus));
    }
}
