use super::{
    BRANCH_TEXT, TerminalControls, VALIDATION, bounds, named, text_run, worktree_controls,
};
use accesskit::{Action, Invalid, Live, Node, NodeId, Role, TextPosition, TextSelection, Toggled};
use daedalus_ui::layout::overlays::{
    WorktreeListLayout, worktree_branch_intents, worktree_button_rects, worktree_input_rect,
};
use daedalus_ui::state::{AppState, WorktreeControl, WorktreeModalState};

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
    let context_id = NodeId(branch.0 + 5);
    let repository = worktree.repository_context();
    let context = if state.worktree_discovery_supported {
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
    if state.worktree_discovery_supported {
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
