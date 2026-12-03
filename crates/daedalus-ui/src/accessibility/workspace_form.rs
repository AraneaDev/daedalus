use super::{bounds, editable_field, named};
use accesskit::{Action, ActionData, ActionRequest, Invalid, Live, Node, NodeId, Role, TreeId};
use daedalus_ui::layout::Rect;
use daedalus_ui::state::{ActiveOverlay, AppState};
use daedalus_ui::workspace_form::{Control, WorkspaceForm, WorkspaceFormAction};

// The high bit keeps form control IDs separate from the worktree dialog's IDs.
pub(super) fn form_node(form: &WorkspaceForm, offset: u64) -> NodeId {
    NodeId((1 << 63) | form.session().wrapping_mul(16) | offset)
}

pub(super) fn control_node(form: &WorkspaceForm, control: Control) -> NodeId {
    match control {
        Control::Name => form_node(form, 0),
        Control::Folder => form_node(form, 1),
        Control::Cancel => form_node(form, 2),
        Control::Save => form_node(form, 3),
        Control::CreateOnly => form_node(form, 7),
        Control::RetryRecent => form_node(form, 9),
        Control::Recent(i) => NodeId((0b110 << 61) | form.recent_row_id(i)),
    }
}

fn recent_list_node(form: &WorkspaceForm) -> NodeId {
    NodeId((0b111 << 61) | form.session())
}

pub(crate) fn workspace_action(
    state: &mut AppState,
    request: &ActionRequest,
) -> Option<WorkspaceFormAction> {
    if state.active_overlay() != Some(ActiveOverlay::WorkspaceForm)
        || request.target_tree != TreeId::ROOT
    {
        return None;
    }
    let form = &mut state.workspace_form;
    let control = form
        .ordered_controls()
        .into_iter()
        .find(|c| form.enabled(*c) && control_node(form, *c) == request.target_node)?;
    match request.action {
        Action::Focus => {
            if control != form.focus || matches!(control, Control::Recent(_)) {
                form.set_focus(control);
            }
        }
        Action::ScrollIntoView => {
            let Control::Recent(index) = control else {
                return None;
            };
            form.reveal_recent(index);
        }
        Action::Click if form.value(control).is_none() => return Some(form.activate(control)),
        Action::SetValue if form.value(control).is_some() => {
            let Some(ActionData::Value(text)) = &request.data else {
                return None;
            };
            form.set_value(control, text);
        }
        _ => return None,
    }
    Some(WorkspaceFormAction::None)
}

pub(super) fn workspace_fields(
    form: &WorkspaceForm,
    dialog: &mut Node,
    nodes: &mut Vec<(NodeId, Node)>,
    modal: Rect,
) -> NodeId {
    dialog.set_bounds(bounds(modal));
    let error_id = form_node(form, 6);
    if let Some(message) = &form.error {
        let mut alert = named(Role::Alert, message);
        alert.set_live(Live::Assertive);
        dialog.push_child(error_id);
        nodes.push((error_id, alert));
    }
    let list_id = recent_list_node(form);
    let mut list = form
        .recent_heading(modal)
        .zip(form.recent_viewport(modal))
        .map(|(heading, viewport)| {
            let mut list = named(Role::List, "Recent projects");
            list.set_bounds(bounds(Rect::new(
                heading.x,
                heading.y,
                heading.width,
                viewport.bottom() - heading.y,
            )));
            list
        });
    let status = form.recent_message().zip(form.recent_feedback(modal));
    let mut status = status.map(|(message, rect)| {
        let mut node = named(Role::Status, message);
        node.set_bounds(bounds(rect));
        node.set_live(Live::Polite);
        node
    });
    let status_id = form_node(form, 8);
    let visible = form.controls(modal);
    for control in form.ordered_controls() {
        if !matches!(control, Control::Folder | Control::Name)
            && let Some(status) = status.take()
        {
            dialog.push_child(status_id);
            nodes.push((status_id, status));
        }
        let id = control_node(form, control);
        let label = match control {
            Control::Name if form.name_is_fixed() => "Workspace name",
            Control::Name => "Name (optional)",
            Control::Folder => "Folder",
            Control::Cancel if form.submitting() => "Dismiss",
            Control::Cancel => "Cancel",
            Control::Save => "Review setup",
            Control::CreateOnly => "Create only",
            Control::RetryRecent => "Retry recent projects",
            Control::Recent(_) => "",
        };
        let mut node = if let Control::Recent(i) = control {
            let project = &form.recent()[i];
            let mut node = named(
                Role::ListItem,
                format!("{}, {}", project.name, project.root_dir.display()),
            );
            if project.has_setup {
                node.set_description("Open saved setup");
            }
            node.add_action(Action::Click);
            node
        } else if let Some(value) = form.value(control) {
            let offset = if control == Control::Name { 0 } else { 1 };
            let run_id = form_node(form, offset + 4);
            let mut node = editable_field(label, value, run_id, form.selection(control), nodes);
            if control == Control::Name {
                node.clear_required();
            }
            if control == Control::Folder
                && form.error.as_deref().is_some_and(|message| {
                    message == "Enter the workspace folder."
                        || message.contains("root_dir does not exist")
                })
            {
                node.set_invalid(Invalid::True);
                node.set_error_message(error_id);
            }
            node
        } else {
            let mut node = named(Role::Button, label);
            node.add_action(Action::Click);
            node
        };
        if let Some((_, rect)) = visible.iter().find(|(candidate, _)| *candidate == control) {
            node.set_bounds(bounds(*rect));
        }
        if form.enabled(control) {
            node.add_action(Action::Focus);
            if matches!(control, Control::Recent(_)) {
                node.add_action(Action::ScrollIntoView);
            }
        } else {
            node.set_disabled();
            node.remove_action(Action::Click);
            node.remove_action(Action::SetValue);
        }
        match (&mut list, control) {
            (Some(list), Control::Recent(index)) => {
                if index == 0 {
                    dialog.push_child(list_id);
                }
                list.push_child(id);
            }
            _ => dialog.push_child(id),
        }
        nodes.push((id, node));
    }
    if let Some(list) = list {
        nodes.push((list_id, list));
    }
    control_node(form, form.focus)
}
