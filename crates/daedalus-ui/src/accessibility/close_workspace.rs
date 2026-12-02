use super::{CLOSE, TerminalControls, bounds, named};
use accesskit::{Action, ActionRequest, Node, NodeId, Role, Toggled};
use daedalus_ui::input::UiAction;
use daedalus_ui::layout::overlays::{close_modal_control_rect, close_workspace_modal_rect};
use daedalus_ui::state::{
    AppState, CloseWorkspaceControl as Control, CloseWorkspaceModalState, ConnectionState,
};

fn control_id(control: Control, base: NodeId) -> NodeId {
    NodeId(base.0 + control as u64)
}

fn control_node(control: Control, modal: &CloseWorkspaceModalState, connected: bool) -> Node {
    let (label, checked) = match control {
        Control::Compose => ("Stop Docker Compose", Some(modal.compose_down)),
        Control::Worktree => ("Remove Git worktree", Some(modal.remove_worktree)),
        Control::Force => ("Force removal", Some(modal.force_remove_worktree)),
        Control::Cancel => ("Cancel", None),
        Control::Confirm if !connected => ("Reconnect to close", None),
        Control::Confirm => ("Close workspace", None),
    };
    let Some(checked) = checked else {
        return named(Role::Button, label);
    };
    let mut node = named(Role::CheckBox, label);
    if matches!(control, Control::Compose) && modal.compose_teardown_unavailable {
        node.set_description("Compose teardown is unavailable for this workspace.");
    }
    node.set_toggled(if checked {
        Toggled::True
    } else {
        Toggled::False
    });
    node
}

pub(super) fn append_fields(
    state: &AppState,
    dialog: &mut Node,
    nodes: &mut Vec<(NodeId, Node)>,
    width: f32,
    height: f32,
    scale: f32,
    controls: &mut TerminalControls,
) -> NodeId {
    let modal = &state.close_modal;
    let base = controls.register_close_modal(modal.session());
    let rect = close_workspace_modal_rect(width, height, scale);
    let connected = state.connection == ConnectionState::Connected;
    dialog.set_bounds(bounds(rect));
    for control in Control::ALL {
        let Some(rect) = close_modal_control_rect(control, rect, modal, scale) else {
            continue;
        };
        let id = control_id(control, base);
        let mut node = control_node(control, modal, connected);
        node.set_bounds(bounds(rect));
        if control.enabled(modal, connected) {
            node.add_action(Action::Click);
            node.add_action(Action::Focus);
        } else {
            node.set_disabled();
        }
        dialog.push_child(id);
        nodes.push((id, node));
    }
    modal
        .focused_control(connected)
        .map_or(CLOSE, |control| control_id(control, base))
}

pub(super) fn action(
    state: &AppState,
    request: &ActionRequest,
    controls: &TerminalControls,
) -> Option<UiAction> {
    let modal = &state.close_modal;
    let base = controls.close_modal_base(modal.session())?;
    let connected = state.connection == ConnectionState::Connected;
    let control = Control::ALL.into_iter().find(|&control| {
        request.target_node == control_id(control, base) && control.enabled(modal, connected)
    })?;
    match request.action {
        Action::Click => Some(control.action()),
        Action::Focus => Some(UiAction::CloseModalFocus(control)),
        _ => None,
    }
}
