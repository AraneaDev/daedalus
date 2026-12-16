use super::{TerminalControls, bounds, named, text_run};
use accesskit::{
    Action, ActionData, ActionRequest, Invalid, Live, Node, NodeId, Role, TextPosition,
    TextSelection, Toggled,
};
use daedalus_ui::input::{UiAction, filter_modal_text};
use daedalus_ui::layout::overlays::{
    WorktreeListLayout, worktree_branch_intents, worktree_button_rects, worktree_input_rect,
    worktree_target_rects,
};
use daedalus_ui::state::{AppState, ConnectionState, WorktreeControl, WorktreeModalState};

pub(super) const VALIDATION: NodeId = NodeId(12);
pub(super) const BRANCH_TEXT: NodeId = NodeId(13);

pub(super) fn worktree_controls(state: &AppState) -> (NodeId, NodeId, NodeId) {
    // Queued platform actions from a prior dialog must not affect its successor.
    let first = 100 + state.worktree_modal.session() * 16;
    (NodeId(first), NodeId(first + 1), NodeId(first + 2))
}

pub(super) fn action(
    state: &AppState,
    request: &ActionRequest,
    controls: &TerminalControls,
) -> Option<UiAction> {
    let (branch, cancel, create) = worktree_controls(state);
    if state.daemon_features.worktree_target && !state.worktree_modal.submitting {
        for (index, (control, ..)) in state.worktree_modal.target_fields().into_iter().enumerate() {
            if request.target_node == NodeId(branch.0 + 8 + index as u64) {
                return match (&request.action, &request.data) {
                    (Action::Focus, _) => Some(UiAction::WorktreeFocus(control)),
                    (Action::SetValue, Some(ActionData::Value(value))) => {
                        let text = if value.is_empty() {
                            String::new()
                        } else {
                            filter_modal_text(value, control == WorktreeControl::Path)?
                        };
                        Some(UiAction::WorktreeTargetSetText(control, text))
                    }
                    _ => None,
                };
            }
        }
    }
    if request.target_node == branch && request.action == Action::SetValue {
        let Some(ActionData::Value(value)) = &request.data else {
            return None;
        };
        let text = if value.is_empty() {
            String::new()
        } else {
            filter_modal_text(value, false)?
        };
        return Some(UiAction::WorktreeModalSetText(text));
    }
    if request.action == Action::Focus {
        if request.target_node == branch {
            return Some(UiAction::WorktreeFocus(WorktreeControl::Branch));
        }
        if request.target_node == cancel {
            return Some(UiAction::WorktreeFocus(WorktreeControl::Cancel));
        }
        if request.target_node == create && state.can_create_worktree() {
            return Some(UiAction::WorktreeFocus(WorktreeControl::Create));
        }
    }
    if let Some(index @ 6..=7) = request.target_node.0.checked_sub(branch.0) {
        let intent = WorktreeModalState::BRANCH_INTENTS[(index - 6) as usize];
        return match request.action {
            Action::Click => Some(UiAction::WorktreeSelectBranch(intent)),
            Action::Focus if state.worktree_modal.branch_intent() == intent => {
                Some(UiAction::WorktreeFocus(WorktreeControl::Intent))
            }
            _ => None,
        };
    }
    if matches!(request.action, Action::Click | Action::Focus)
        && state.daemon_features.worktree_discovery
        && state.connection == ConnectionState::Connected
    {
        let modal = &state.worktree_modal;
        if !modal.submitting
            && let Some(path) = controls
                .modal_ids
                .worktree_open_path(modal.session(), request.target_node)
            && modal.worktrees.iter().any(|tree| tree.path == path)
        {
            return Some(if request.action == Action::Focus {
                UiAction::WorktreeFocusCheckout(path.to_owned())
            } else {
                UiAction::WorktreeOpenCheckout(path.to_owned())
            });
        }
        if request.target_node.0 == branch.0 + 4 && modal.discovery_error.is_some() {
            return Some(if request.action == Action::Focus {
                UiAction::WorktreeFocus(WorktreeControl::Checkouts)
            } else {
                UiAction::WorktreeRefresh
            });
        }
    }
    if request.action != Action::Click {
        return None;
    }
    if request.target_node == cancel {
        Some(UiAction::WorktreeModalCancel)
    } else if request.target_node == create && state.can_create_worktree() {
        Some(UiAction::WorktreeModalConfirm)
    } else {
        None
    }
}

pub(super) fn append_fields(
    state: &AppState,
    node: &mut Node,
    nodes: &mut Vec<(NodeId, Node)>,
    (width, height, scale): (f32, f32, f32),
    controls: &mut TerminalControls,
) -> NodeId {
    let (branch, cancel, create) = worktree_controls(state);
    let worktree = &state.worktree_modal;
    let (modal, list) = WorktreeListLayout::for_view(
        width,
        height,
        scale,
        worktree.worktrees.len(),
        worktree.checkout_scroll,
    );
    node.set_bounds(bounds(modal));
    let mut field = named(Role::TextInput, "Branch name");
    field.set_bounds(bounds(worktree_input_rect(modal, scale)));
    let run = text_run(&state.worktree_modal.branch_input);
    let caret = TextPosition {
        node: BRANCH_TEXT,
        character_index: run.character_lengths().len(),
    };
    field.push_child(BRANCH_TEXT);
    field.set_text_selection(TextSelection {
        anchor: caret,
        focus: caret,
    });
    nodes.push((BRANCH_TEXT, run));
    field.set_required();
    field.add_action(Action::SetValue);
    field.add_action(Action::Focus);
    if state.worktree_modal.missing_branch() {
        field.set_invalid(Invalid::True);
        field.set_error_message(VALIDATION);
    }
    node.push_child(branch);
    nodes.push((branch, field));
    let mut focus = branch;
    for (index, (intent, rect)) in WorktreeModalState::BRANCH_INTENTS
        .into_iter()
        .zip(worktree_branch_intents(modal, scale))
        .enumerate()
    {
        let id = NodeId(branch.0 + 6 + index as u64);
        let selected = worktree.branch_intent() == intent;
        let mut option = named(
            Role::RadioButton,
            WorktreeModalState::branch_intent_label(intent),
        );
        option.set_bounds(bounds(rect));
        option.set_toggled(if selected {
            Toggled::True
        } else {
            Toggled::False
        });
        option.add_action(Action::Click);
        if selected {
            option.add_action(Action::Focus);
        }
        node.push_child(id);
        nodes.push((id, option));
        if worktree.focus == WorktreeControl::Intent && selected {
            focus = id;
        }
    }
    if state.daemon_features.worktree_target {
        for (index, ((control, label, value, placeholder), rect)) in worktree
            .target_fields()
            .into_iter()
            .zip(worktree_target_rects(modal, scale))
            .enumerate()
        {
            let id = NodeId(branch.0 + 8 + index as u64);
            let text_id = NodeId(id.0 + 2);
            let mut field = named(Role::TextInput, label);
            field.set_bounds(bounds(rect));
            field.set_placeholder(placeholder);
            let run = text_run(value);
            let caret = TextPosition {
                node: text_id,
                character_index: run.character_lengths().len(),
            };
            field.push_child(text_id);
            field.set_text_selection(TextSelection {
                anchor: caret,
                focus: caret,
            });
            if worktree.submitting {
                field.set_disabled();
            } else {
                field.add_action(Action::SetValue);
                field.add_action(Action::Focus);
            }
            node.push_child(id);
            nodes.push((text_id, run));
            nodes.push((id, field));
            if worktree.focus == control {
                focus = id;
            }
        }
    }
    let context_id = NodeId(branch.0 + 5);
    let repository = worktree.repository_context();
    let context = if state.daemon_features.worktree_discovery {
        let mut heading = named(Role::Label, "Open existing checkout");
        if let Some(repository) = repository {
            heading.set_description(repository);
        }
        Some(heading)
    } else {
        repository.map(|repository| named(Role::Label, repository))
    };
    if let Some(context) = context {
        node.push_child(context_id);
        nodes.push((context_id, context));
    }
    if state.daemon_features.worktree_discovery {
        let connected = state.connection == daedalus_ui::state::ConnectionState::Connected;
        if list.visible.is_empty() {
            let retry = worktree.discovery_error.is_some();
            let id = NodeId(branch.0 + 4);
            let mut item = named(
                if retry { Role::Button } else { Role::Status },
                worktree.worktree_status(),
            );
            item.set_bounds(bounds(list.row(0)));
            if let Some(error) = &worktree.discovery_error {
                item.set_description(error);
                item.set_keyboard_shortcut("F5");
                if connected {
                    item.add_action(Action::Click);
                    item.add_action(Action::Focus);
                } else {
                    item.set_disabled();
                }
            } else {
                item.set_live(Live::Polite);
            }
            if retry && worktree.focus == WorktreeControl::Checkouts {
                focus = id;
            }
            node.push_child(id);
            nodes.push((id, item));
        }
        for index in list.visible.clone() {
            let checkout = &worktree.worktrees[index];
            let id = controls.register_worktree(worktree.session(), &checkout.path);
            let mut item = named(
                Role::Button,
                format!(
                    "Open checkout · {}",
                    WorktreeModalState::checkout_label(checkout)
                ),
            );
            item.set_bounds(bounds(list.row(index)));
            if index == worktree.worktree_index {
                item.set_keyboard_shortcut("Shift+Enter");
                if worktree.focus == WorktreeControl::Checkouts {
                    focus = id;
                }
            }
            if connected && !worktree.submitting {
                item.add_action(Action::Click);
                item.add_action(Action::Focus);
            } else {
                item.set_disabled();
            }
            node.push_child(id);
            nodes.push((id, item));
        }
    }
    if let Some((message, error)) = worktree.submission_status() {
        let id = NodeId(branch.0 + 3);
        let message = match worktree.commit() {
            Some(commit) if !worktree.submitting => format!("Commit {commit} · {message}"),
            _ => message.to_owned(),
        };
        let mut status = named(if error { Role::Alert } else { Role::Status }, message);
        status.set_live(if error { Live::Assertive } else { Live::Polite });
        node.push_child(id);
        nodes.push((id, status));
    }
    let (cancel_rect, create_rect) = worktree_button_rects(modal, scale);
    for (button_id, name, enabled, rect) in [
        (cancel, "Cancel", true, cancel_rect),
        (
            create,
            "Create worktree",
            state.can_create_worktree(),
            create_rect,
        ),
    ] {
        let mut button = named(Role::Button, name);
        button.set_bounds(bounds(rect));
        if enabled {
            button.add_action(Action::Click);
            button.add_action(Action::Focus);
        } else {
            button.set_disabled();
        }
        node.push_child(button_id);
        nodes.push((button_id, button));
    }
    match worktree.focus {
        WorktreeControl::Cancel => focus = cancel,
        WorktreeControl::Create if state.can_create_worktree() => focus = create,
        _ => {}
    }
    if state.worktree_modal.missing_branch() {
        let mut alert = named(Role::Alert, "Enter a branch name");
        alert.set_live(Live::Assertive);
        node.push_child(VALIDATION);
        nodes.push((VALIDATION, alert));
    }
    focus
}
