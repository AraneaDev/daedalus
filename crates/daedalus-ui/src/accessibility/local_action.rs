use super::{TerminalControls, bounds, named};
use accesskit::{Action, ActionRequest, Node, NodeId, Role};
use daedalus_ui::input::UiAction;
use daedalus_ui::layout::overlays::local_action_rects;
use daedalus_ui::state::AppState;

pub(super) fn append(
    state: &AppState,
    dialog: &mut Node,
    nodes: &mut Vec<(NodeId, Node)>,
    viewport: (f32, f32, f32),
    controls: &mut TerminalControls,
) -> NodeId {
    let prompt = state
        .local_prompt
        .prompt
        .as_ref()
        .expect("visible approval prompt");
    let base = controls.register_local_prompt(prompt.approval_id);
    let (modal, rects) = local_action_rects(viewport.0, viewport.1, viewport.2);
    dialog.set_bounds(bounds(modal));
    for (offset, (rect, label)) in rects
        .into_iter()
        .zip(["Decline", prompt.approval_label()])
        .enumerate()
    {
        let id = NodeId(base.0 + offset as u64);
        let mut button = named(Role::Button, label);
        button.set_bounds(bounds(rect));
        button.add_action(Action::Click);
        button.add_action(Action::Focus);
        dialog.push_child(id);
        nodes.push((id, button));
    }
    NodeId(base.0 + u64::from(state.local_prompt.approve_focused))
}

pub(super) fn action(
    state: &AppState,
    request: &ActionRequest,
    controls: &TerminalControls,
) -> Option<UiAction> {
    let base = controls
        .modal_ids
        .local_prompt_base(state.local_prompt.prompt.as_ref()?.approval_id)?;
    let approve = if request.target_node == base {
        false
    } else if request.target_node == NodeId(base.0 + 1) {
        true
    } else {
        return None;
    };
    match request.action {
        Action::Click => Some(UiAction::DecideLocalAction(approve)),
        Action::Focus => Some(UiAction::FocusLocalAction(Some(approve))),
        _ => None,
    }
}
