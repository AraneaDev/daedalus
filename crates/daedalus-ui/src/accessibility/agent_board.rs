use super::{bounds, editable_field, editable_multiline_field, named};
use accesskit::{
    Action as AccessAction, ActionData, ActionRequest, Live, Node, NodeId, Role, TreeId,
};
use daedalus_proto::{WorkspaceId, agent_bus::Request};
use daedalus_ui::{
    agent_board::{self, Action, Appearance, EditorKind, Item, PlanAction},
    layout::{WorkspaceControl, WorkspaceLayout},
    state::{AppState, ConnectionState},
};
use std::hash::{DefaultHasher, Hash, Hasher};

const BOARD: NodeId = NodeId(28);
const TOGGLE: NodeId = NodeId(29);
const EDITOR_FEEDBACK: NodeId = NodeId(32);
const OUTCOME_GROUP: NodeId = NodeId(33);

fn item_id(
    workspace: WorkspaceId,
    editor_session: Option<uuid::Uuid>,
    index: usize,
    item: &Item,
) -> NodeId {
    let mut hash = DefaultHasher::new();
    workspace.hash(&mut hash);
    editor_session.hash(&mut hash);
    if let Some(action) = &item.action {
        format!("{action:?}").hash(&mut hash);
    } else {
        index.hash(&mut hash);
    }
    NodeId(0x5a00_0000_0000_0000 | (hash.finish() & 0x00ff_ffff_ffff_ffff))
}

pub(super) fn append(
    state: &AppState,
    layout: &WorkspaceLayout,
    scale: f32,
    root: &mut Node,
    nodes: &mut Vec<(NodeId, Node)>,
) -> Option<NodeId> {
    let workspace = state.active_workspace_id?;
    if let Some(toolbar) = layout.workspace_toolbar(scale) {
        let control = WorkspaceControl::AgentBoard;
        let mut button = named(Role::Button, control.label(state));
        button.add_action(AccessAction::Click);
        button.set_bounds(bounds(toolbar.rect(control)));
        button.set_keyboard_shortcut(if cfg!(target_os = "macos") {
            "Cmd+Shift+G"
        } else {
            "Ctrl+Shift+G"
        });
        root.push_child(TOGGLE);
        nodes.push((TOGGLE, button));
    }
    let mut focus = None;
    if let Some(board) = &layout.agent_board {
        let mut node = named(Role::Group, "Agent Board");
        node.set_bounds(bounds(board.bounds));
        let mut next_editor_run = 1u64 << 63;
        let mut outcome_group = None;
        for (index, item) in board.items.iter().enumerate() {
            if matches!(
                item.appearance,
                Appearance::EditorFeedback | Appearance::AttentionSurface
            ) {
                continue;
            }
            let id = item_id(workspace, board.editor_session, index, item);
            if let Some(Action::Field(field, session)) = &item.action
                && let Some(editor) = state
                    .agent_board
                    .editor
                    .as_ref()
                    .filter(|editor| editor.session == *session)
            {
                let value = editor.value(*field);
                let selection = editor.selection_endpoints(*field);
                let mut child = if field.is_multiline() {
                    let mut field_node = editable_multiline_field(
                        field.label(),
                        value,
                        selection,
                        &mut next_editor_run,
                        nodes,
                    );
                    if *field != agent_board::Field::Artifacts {
                        field_node.set_required();
                    }
                    field_node.set_description(
                        "Shift+Enter adds a line. Page Up and Page Down show more lines.",
                    );
                    field_node
                } else {
                    let run = NodeId(id.0 ^ 0x0100_0000_0000_0000);
                    editable_field(field.label(), value, run, selection, nodes)
                };
                child.set_bounds(bounds(item.rect));
                child.add_action(AccessAction::Focus);
                if item.action == state.agent_board.focused {
                    focus = Some(id);
                }
                node.push_child(id);
                nodes.push((id, child));
                continue;
            }
            let is_outcome = matches!(item.action, Some(Action::SetOutcome(_)));
            let mut child = named(
                if is_outcome {
                    Role::RadioButton
                } else if item.action.is_some()
                    || matches!(
                        item.appearance,
                        Appearance::DisabledRemove(_) | Appearance::DisabledAttention
                    )
                {
                    Role::Button
                } else if matches!(
                    item.appearance,
                    Appearance::ActivityStatus { .. } | Appearance::Notice
                ) {
                    Role::Status
                } else if matches!(
                    item.appearance,
                    Appearance::Title
                        | Appearance::EditorTitle
                        | Appearance::Section
                        | Appearance::AttentionTitle
                        | Appearance::Context
                ) {
                    Role::Heading
                } else {
                    Role::Label
                },
                item.label.clone(),
            );
            child.set_bounds(bounds(item.rect));
            if matches!(
                item.appearance,
                Appearance::ActivityStatus { .. } | Appearance::Notice
            ) {
                child.set_live(Live::Polite);
            }
            if let Appearance::DisabledRemove(blocker) = item.appearance {
                child.set_disabled();
                child.set_description(blocker.message());
            }
            if item.appearance == Appearance::DisabledAttention {
                child.set_disabled();
            }
            if let Some(description) = item.description.as_deref() {
                child.set_description(description);
            }
            if let Some(recipient) = item.task_recipient(&state.agent_board) {
                child.set_description(format!("To {recipient}"));
            }
            if let Some(action) = &item.action {
                if *action == Action::CheckBoard
                    && (!state.agent_board.can_refresh_board()
                        || state.connection != ConnectionState::Connected)
                {
                    child.set_disabled();
                } else {
                    child.add_action(AccessAction::Click);
                }
                if is_outcome
                    || matches!(
                        action,
                        Action::Plan(
                            PlanAction::SelectLead(..)
                                | PlanAction::ToggleTeammate(..)
                                | PlanAction::SelectAssignee(..)
                                | PlanAction::ConfirmStopped(..)
                        )
                    )
                {
                    child.set_toggled((item.appearance == Appearance::Selected).into());
                } else {
                    child.set_selected(matches!(
                        item.appearance,
                        Appearance::Selected | Appearance::Task { selected: true }
                    ));
                }
                child.add_action(AccessAction::Focus);
                match action {
                    Action::TaskFilter => {
                        child.set_expanded(state.agent_board.task_filter_open);
                    }
                    Action::ParticipantPicker(field, session) => {
                        if let Some(editor) = state
                            .agent_board
                            .editor
                            .as_ref()
                            .filter(|editor| editor.session == *session)
                        {
                            child.set_expanded(editor.open_participant_picker == Some(*field));
                        }
                    }
                    Action::Lead(name)
                    | Action::Inbox(name)
                    | Action::ParticipantTasks(name)
                    | Action::Edit(EditorKind::Reconnect(name))
                    | Action::Request(Request::Claim { name } | Request::Leave { name }) => {
                        child.set_description(name.clone());
                    }
                    Action::Focus(pane)
                    | Action::Edit(EditorKind::Join(pane) | EditorKind::Rebind { pane, .. }) => {
                        child.set_description(agent_board::pane_name(state, *pane));
                    }
                    _ => {}
                }
                if focus.is_none() && item.action == state.agent_board.focused {
                    focus = Some(id);
                }
            }
            if is_outcome {
                let group = outcome_group.get_or_insert_with(|| {
                    node.push_child(OUTCOME_GROUP);
                    named(Role::RadioGroup, "Outcome")
                });
                group.push_child(id);
            } else {
                node.push_child(id);
            }
            nodes.push((id, child));
        }
        if let Some(group) = outcome_group {
            nodes.push((OUTCOME_GROUP, group));
        }
        if state.agent_board.workspace == Some(workspace)
            && board.editor_session.is_some()
            && let Some((message, failed)) = state.agent_board.editor_feedback()
        {
            let mut feedback = named(if failed { Role::Alert } else { Role::Status }, message);
            feedback.set_live(if failed {
                Live::Assertive
            } else {
                Live::Polite
            });
            node.push_child(EDITOR_FEEDBACK);
            nodes.push((EDITOR_FEEDBACK, feedback));
        }
        root.push_child(BOARD);
        nodes.push((BOARD, node));
        if focus.is_none() {
            focus = board
                .items
                .iter()
                .enumerate()
                .find(|(_, item)| item.action.is_some())
                .map(|(index, item)| item_id(workspace, board.editor_session, index, item));
        }
    }
    focus
}

pub(super) fn action(
    state: &AppState,
    layout: &WorkspaceLayout,
    request: &ActionRequest,
) -> Option<Action> {
    if request.target_tree != TreeId::ROOT {
        return None;
    }
    if layout.workspace_header.is_some()
        && request.target_node == TOGGLE
        && request.action == AccessAction::Click
    {
        return Some(Action::Toggle);
    }
    let board = layout.agent_board.as_ref()?;
    let workspace = state.active_workspace_id?;
    let item = board.items.iter().enumerate().find_map(|(index, item)| {
        (item_id(workspace, board.editor_session, index, item) == request.target_node)
            .then_some(item)
    })?;
    match (&item.action, request.action, request.data.as_ref()) {
        (
            Some(Action::Field(field, session)),
            AccessAction::SetValue,
            Some(ActionData::Value(text)),
        ) => {
            let text = field.filter_input(text).unwrap_or_default();
            Some(Action::SetField(*field, *session, text))
        }
        (action, AccessAction::Click | AccessAction::Focus, _) => action.clone(),
        _ => None,
    }
}
