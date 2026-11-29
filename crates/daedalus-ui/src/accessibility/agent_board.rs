use super::{bounds, editable_field, named};
use accesskit::{Action as AccessAction, ActionData, ActionRequest, Node, NodeId, Role, TreeId};
use daedalus_proto::WorkspaceId;
use daedalus_ui::{
    agent_board::{self, Action, Appearance, Item, PlanAction},
    layout::WorkspaceLayout,
    state::AppState,
};
use std::hash::{DefaultHasher, Hash, Hasher};

const BOARD: NodeId = NodeId(28);
const TOGGLE: NodeId = NodeId(29);

fn item_id(
    workspace: WorkspaceId,
    editor_session: Option<uuid::Uuid>,
    index: usize,
    item: &Item,
) -> NodeId {
    let mut hash = DefaultHasher::new();
    workspace.hash(&mut hash);
    editor_session.hash(&mut hash);
    index.hash(&mut hash);
    if let Some(action) = &item.action {
        format!("{action:?}").hash(&mut hash);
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
    let header = layout.workspace_header?;
    let workspace = state.active_workspace_id?;
    let toggle = agent_board::header_button(header, scale, layout.agent_board.is_some());
    let mut button = named(Role::Button, "Agent board");
    button.add_action(AccessAction::Click);
    button.set_bounds(bounds(toggle.rect));
    button.set_expanded(layout.agent_board.is_some());
    root.push_child(TOGGLE);
    nodes.push((TOGGLE, button));
    let mut focus = (state.agent_board.focused.as_ref() == Some(&Action::Toggle)).then_some(TOGGLE);
    if let Some(board) = &layout.agent_board {
        let mut node = named(Role::Group, "Agent coordination");
        node.set_bounds(bounds(board.bounds));
        for (index, item) in board.items.iter().enumerate().filter(|(_, item)| {
            !item.label.is_empty() && item.rect.bottom() <= board.bounds.bottom()
        }) {
            let id = item_id(workspace, board.editor_session, index, item);
            if let Some(Action::Field(field, session)) = &item.action
                && let Some(editor) = state
                    .agent_board
                    .editor
                    .as_ref()
                    .filter(|editor| editor.session == *session)
            {
                let value = editor.value(*field);
                let run = NodeId(id.0 ^ 0x0100_0000_0000_0000);
                let mut child =
                    editable_field(field.label(), value, run, value.len()..value.len(), nodes);
                if *field == agent_board::Field::Artifacts {
                    child.clear_required();
                }
                child.set_bounds(bounds(item.rect));
                child.add_action(AccessAction::Focus);
                if item.action == state.agent_board.focused {
                    focus = Some(id);
                }
                node.push_child(id);
                nodes.push((id, child));
                continue;
            }
            let mut child = named(
                if item.action.is_some() {
                    Role::Button
                } else {
                    Role::Label
                },
                item.label.clone(),
            );
            child.set_bounds(bounds(item.rect));
            if let Some(action) = &item.action {
                child.add_action(AccessAction::Click);
                if matches!(
                    action,
                    Action::Plan(
                        PlanAction::SelectLead(..)
                            | PlanAction::ToggleTeammate(..)
                            | PlanAction::SelectAssignee(..)
                            | PlanAction::ConfirmStopped(..)
                    )
                ) {
                    child.set_toggled((item.appearance == Appearance::Selected).into());
                }
                if focus.is_none() && item.action == state.agent_board.focused {
                    focus = Some(id);
                }
            }
            node.push_child(id);
            nodes.push((id, child));
        }
        root.push_child(BOARD);
        nodes.push((BOARD, node));
    }
    focus
}

pub(super) fn action(
    state: &AppState,
    layout: &WorkspaceLayout,
    request: &ActionRequest,
) -> Option<Action> {
    if request.target_tree != TreeId::ROOT || layout.workspace_header.is_none() {
        return None;
    }
    if request.target_node == TOGGLE && request.action == AccessAction::Click {
        return Some(Action::Toggle);
    }
    let board = layout.agent_board.as_ref()?;
    let workspace = state.active_workspace_id?;
    let item = board.items.iter().enumerate().find_map(|(index, item)| {
        (item.rect.bottom() <= board.bounds.bottom()
            && item_id(workspace, board.editor_session, index, item) == request.target_node)
            .then_some(item)
    })?;
    match (&item.action, request.action, request.data.as_ref()) {
        (
            Some(Action::Field(field, session)),
            AccessAction::SetValue,
            Some(ActionData::Value(text)),
        ) => {
            let text = daedalus_ui::input::filter_modal_text(text, true).unwrap_or_default();
            Some(Action::SetField(*field, *session, text))
        }
        (Some(Action::Field(field, session)), AccessAction::Focus, _) => {
            Some(Action::Field(*field, *session))
        }
        (action, AccessAction::Click, _) => action.clone(),
        _ => None,
    }
}
