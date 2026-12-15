use super::{TerminalControls, bounds, named};
use accesskit::{Action, ActionData, ActionRequest, Node, NodeId, Orientation, Role, TreeId};
use daedalus_ui::input::UiAction;
use daedalus_ui::layout::{Divider, DividerChange, WorkspaceLayout};
use daedalus_ui::state::AppState;

pub(super) fn append(
    state: &AppState,
    layout: &WorkspaceLayout,
    scale: f32,
    controls: &mut TerminalControls,
    root: &mut Node,
    nodes: &mut Vec<(NodeId, Node)>,
) -> Option<NodeId> {
    let workspace = state.active_workspace_id?;
    let handles = layout.dividers(scale);
    let base = controls.register_dividers(workspace, handles.iter().map(|h| h.divider).collect());
    let mut focus = None;
    for (i, handle) in handles.into_iter().enumerate() {
        let divider = handle.divider;
        let (label, orientation) = match divider {
            Divider::Task { .. } => (
                "Resize task panes",
                if divider.is_column() {
                    Orientation::Vertical
                } else {
                    Orientation::Horizontal
                },
            ),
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
        let id = NodeId(base.0 + i as u64);
        let mut node = named(Role::Splitter, label);
        node.set_orientation(orientation);
        let percent = 100. * (handle.center - handle.origin) / handle.extent.max(1.);
        node.set_numeric_value(f64::from(percent));
        node.set_numeric_value_step(if matches!(divider, Divider::Task { .. }) {
            5.
        } else {
            2.5
        });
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
    let keys = layout
        .dividers(1.)
        .into_iter()
        .map(|h| h.divider)
        .collect::<Vec<_>>();
    let base = controls
        .modal_ids
        .divider_base(state.active_workspace_id?, &keys)?;
    let divider = *keys.get(request.target_node.0.checked_sub(base.0)? as usize)?;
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
