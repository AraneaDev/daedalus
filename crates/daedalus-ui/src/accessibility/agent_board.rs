use super::{bounds, named};
use accesskit::{Action as AccessAction, ActionRequest, Node, NodeId, Role};
use daedalus_ui::{
    agent_board::{self, Action, Item},
    layout::WorkspaceLayout,
    state::AppState,
};
use std::hash::{DefaultHasher, Hash, Hasher};

const BOARD: NodeId = NodeId(28);
const TOGGLE: NodeId = NodeId(29);

fn item_id(index: usize, item: &Item) -> NodeId {
    let mut hash = DefaultHasher::new();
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
            let id = item_id(index, item);
            let mut child = named(
                if item.action.is_some() {
                    Role::Button
                } else {
                    Role::Label
                },
                item.label.clone(),
            );
            child.set_bounds(bounds(item.rect));
            if item.action.is_some() {
                child.add_action(AccessAction::Click);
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

pub(super) fn action(layout: &WorkspaceLayout, request: &ActionRequest) -> Option<Action> {
    if request.action != AccessAction::Click || layout.workspace_header.is_none() {
        return None;
    }
    if request.target_node == TOGGLE {
        return Some(Action::Toggle);
    }
    let board = layout.agent_board.as_ref()?;
    board.items.iter().enumerate().find_map(|(index, item)| {
        (item.rect.bottom() <= board.bounds.bottom() && item_id(index, item) == request.target_node)
            .then(|| item.action.clone())
            .flatten()
    })
}
