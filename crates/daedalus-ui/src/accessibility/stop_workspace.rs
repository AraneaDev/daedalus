use super::{TerminalControls, bounds, named};
use accesskit::{Action, ActionRequest, Live, Node, NodeId, Role};
use daedalus_ui::{
    input::{StopWorkspaceAction, UiAction},
    layout::overlays::confirmation_rects,
    state::AppState,
};

pub(super) fn append(
    state: &AppState,
    dialog: &mut Node,
    nodes: &mut Vec<(NodeId, Node)>,
    (width, height, scale): (f32, f32, f32),
    controls: &mut TerminalControls,
) -> NodeId {
    let modal = &state.stop_workspace_modal;
    let enabled = modal.target.is_some_and(|id| state.can_stop_workspace(id));
    let base = controls.register_stop_workspace(modal.session());
    let (frame, buttons) = confirmation_rects(width, height, scale);
    dialog.set_bounds(bounds(frame));
    for (index, (rect, label)) in buttons
        .into_iter()
        .zip(["Cancel", "Stop workspace"])
        .enumerate()
    {
        let id = NodeId(base.0 + index as u64);
        let mut button = named(Role::Button, label);
        button.set_bounds(bounds(rect));
        if !modal.submitting && (index == 0 || enabled) {
            button.add_action(Action::Focus);
            button.add_action(Action::Click);
        } else {
            button.set_disabled();
        }
        dialog.push_child(id);
        nodes.push((id, button));
    }
    if let Some((message, error)) = modal.submission_status() {
        let id = NodeId(base.0 + 2);
        let mut status = named(if error { Role::Alert } else { Role::Status }, message);
        status.set_live(if error { Live::Assertive } else { Live::Polite });
        dialog.push_child(id);
        nodes.push((id, status));
        if modal.submitting {
            return id;
        }
    }
    NodeId(base.0 + u64::from(modal.confirm_focused && enabled))
}

pub(super) fn action(
    state: &AppState,
    request: &ActionRequest,
    controls: &TerminalControls,
) -> Option<UiAction> {
    let modal = &state.stop_workspace_modal;
    if modal.submitting {
        return None;
    }
    let base = controls.modal_ids.stop_workspace_base(modal.session())?;
    let confirm = request.target_node == NodeId(base.0 + 1);
    if confirm {
        if !state.can_stop_workspace(modal.target?) {
            return None;
        }
    } else if request.target_node != base {
        return None;
    }
    let action = match request.action {
        Action::Focus => StopWorkspaceAction::Focus(confirm),
        Action::Click if confirm => StopWorkspaceAction::Confirm,
        Action::Click => StopWorkspaceAction::Cancel,
        _ => return None,
    };
    Some(UiAction::WorkspaceStop(action))
}
