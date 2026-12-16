use super::{CLOSE, TerminalControls, bounds, named};
use accesskit::{Action, ActionRequest, Live, Node, NodeId, Role, Toggled};
use daedalus_ui::input::UiAction;
use daedalus_ui::layout::overlays::{close_dialog_rect, close_modal_control_rect};
use daedalus_ui::state::{
    AppState, CloseWorkspaceControl as Control, CloseWorkspaceModalState, ConnectionState,
};

fn control_id(control: Control, base: NodeId) -> NodeId {
    // Page controls replace cleanup controls in the same eight-node block.
    let offset = match control {
        Control::Previous => Control::Compose as u64,
        Control::Next => Control::Worktree as u64,
        _ => control as u64,
    };
    NodeId(base.0 + offset)
}

fn control_node(control: Control, modal: &CloseWorkspaceModalState, connected: bool) -> Node {
    let team = modal.team_worktrees_label().unwrap_or_default();
    let (label, checked) = match control {
        Control::Previous => ("Previous workspace", None),
        Control::Next => ("Next workspace", None),
        Control::Compose => ("Stop Docker Compose", Some(modal.compose_down)),
        Control::Worktree => ("Remove Git worktree", Some(modal.remove_worktree)),
        Control::Force => ("Force removal", Some(modal.force_remove_worktree)),
        Control::TeamWorktrees => (team.as_str(), Some(modal.remove_clean_team_worktrees)),
        Control::Cancel => ("Cancel", None),
        Control::Confirm if !connected => ("Reconnect to close", None),
        Control::Confirm if modal.group.is_some() => ("Close group", None),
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
    let rect = close_dialog_rect(width, height, scale, modal);
    let connected = state.connection == ConnectionState::Connected;
    dialog.set_bounds(bounds(rect));
    let context = modal.target_context();
    if !context.is_empty() {
        let id = NodeId(base.0 + 5);
        dialog.push_child(id);
        nodes.push((id, named(Role::Label, context)));
    }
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
    // What closing does to the team: it stops first, and worktrees with changes stay.
    let team: Vec<String> = modal
        .team_note()
        .into_iter()
        .chain(modal.team_ignored_note())
        .map(str::to_string)
        .chain(modal.kept_team_worktrees())
        .collect();
    if !team.is_empty() {
        dialog.set_description(team.join(" "));
    }
    let impact_id = NodeId(base.0 + 6);
    let mut impact = named(
        Role::Status,
        if modal.reviewing_group() {
            modal.group_lines().join(". ")
        } else {
            modal.impact()
        },
    );
    impact.set_live(Live::Polite);
    dialog.push_child(impact_id);
    nodes.push((impact_id, impact));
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
    let base = controls.modal_ids.close_modal_base(modal.session())?;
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
