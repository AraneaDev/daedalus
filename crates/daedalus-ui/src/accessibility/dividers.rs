use super::{TerminalControls, bounds, named};
use accesskit::{Action, ActionData, ActionRequest, Node, NodeId, Orientation, Role, TreeId};
use daedalus_ui::input::UiAction;
use daedalus_ui::layout::{Divider, DividerChange, WorkspaceLayout};
use daedalus_ui::state::AppState;

fn index(divider: Divider) -> u64 {
    match divider {
        Divider::Column => 0,
        Divider::RightRow => 1,
        Divider::UpperRow => 2,
        Divider::LowerRow => 3,
    }
}

pub(super) fn append(
    state: &AppState,
    layout: &WorkspaceLayout,
    scale: f32,
    controls: &mut TerminalControls,
    root: &mut Node,
    nodes: &mut Vec<(NodeId, Node)>,
) -> Option<NodeId> {
    let workspace = state.active_workspace_id?;
    let base = controls.register_dividers(workspace);
    let mut focus = None;
    for handle in layout.dividers(scale) {
        let divider = handle.divider;
        let (label, orientation) = match divider {
            Divider::Column => ("Resize Agent and right terminals", Orientation::Vertical),
            Divider::RightRow => (
                "Resize Service and Runner terminals",
                Orientation::Horizontal,
            ),
            Divider::UpperRow => (
                "Resize Agent and Service terminals",
                Orientation::Horizontal,
            ),
            Divider::LowerRow => (
                "Resize Service and Runner terminals",
                Orientation::Horizontal,
            ),
        };
        let id = NodeId(base.0 + index(divider));
        let mut node = named(Role::Splitter, label);
        node.set_orientation(orientation);
        let percent = 100. * (handle.center - handle.origin) / handle.extent.max(1.);
        node.set_numeric_value(f64::from(percent));
        node.set_numeric_value_step(2.5);
        node.set_bounds(bounds(handle.bounds));
        node.set_keyboard_shortcut("F6");
        for action in [
            Action::Focus,
            Action::Increment,
            Action::Decrement,
            Action::SetValue,
        ] {
            node.add_action(action);
        }
        if state.focused_divider() == Some(divider) {
            focus = Some(id);
        }
        root.push_child(id);
        nodes.push((id, node));
    }
    focus
}

pub(crate) fn action(
    state: &AppState,
    layout: &WorkspaceLayout,
    request: &ActionRequest,
    controls: &TerminalControls,
) -> Option<UiAction> {
    if state.has_input_overlay() || request.target_tree != TreeId::ROOT {
        return None;
    }
    let base = controls
        .modal_ids
        .divider_base(state.active_workspace_id?)?;
    let divider = layout
        .dividers(1.)
        .into_iter()
        .map(|handle| handle.divider)
        .find(|divider| request.target_node == NodeId(base.0 + index(*divider)))?;
    let change = match request.action {
        Action::Focus => return Some(UiAction::FocusDivider(divider)),
        Action::Increment => DividerChange::Increase,
        Action::Decrement => DividerChange::Decrease,
        Action::SetValue => match request.data {
            Some(ActionData::NumericValue(percent)) if percent.is_finite() => {
                DividerChange::Percent(percent.round().clamp(0., 100.) as u8)
            }
            _ => return None,
        },
        _ => return None,
    };
    Some(UiAction::ResizeDivider { divider, change })
}
