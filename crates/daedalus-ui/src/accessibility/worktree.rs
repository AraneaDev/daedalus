use super::{
    BRANCH_TEXT, TerminalControls, VALIDATION, bounds, named, text_run, worktree_controls,
};
use accesskit::{Action, Invalid, Live, Node, NodeId, Role, TextPosition, TextSelection, Toggled};
use daedalus_ui::layout::overlays::{
    worktree_branch_intents, worktree_button_rects, worktree_discovery_rects, worktree_input_rect,
    worktree_modal_rect,
};
use daedalus_ui::state::{AppState, WorktreeModalState};

pub(super) fn append_fields(
    state: &AppState,
    node: &mut Node,
    nodes: &mut Vec<(NodeId, Node)>,
    (width, height, scale): (f32, f32, f32),
    controls: &mut TerminalControls,
) -> NodeId {
    let (branch, cancel, create) = worktree_controls(state);
    let modal = worktree_modal_rect(width, height, scale);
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
    let worktree = &state.worktree_modal;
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
        node.push_child(id);
        nodes.push((id, option));
        if worktree.intent_focused && selected {
            focus = id;
        }
    }
    if state.worktree_discovery_supported {
        let worktree = &state.worktree_modal;
        let connected = state.connection == daedalus_ui::state::ConnectionState::Connected;
        let browse = worktree.worktrees.len() > 1 && connected;
        let open = worktree.selected_worktree().is_some() || worktree.discovery_error.is_some();
        let labels = [
            ("Previous worktree".into(), "Up", browse),
            (
                worktree.worktree_status(),
                if worktree.discovery_error.is_some() {
                    "F5"
                } else {
                    "Shift+Enter"
                },
                open && connected,
            ),
            ("Next worktree".into(), "Down", browse),
        ];
        for (index, ((label, shortcut, enabled), rect)) in labels
            .into_iter()
            .zip(worktree_discovery_rects(modal, scale))
            .enumerate()
        {
            let status = index == 1 && !open;
            let mut control = named(if status { Role::Status } else { Role::Button }, label);
            control.set_bounds(bounds(rect));
            if status {
                control.set_live(Live::Polite);
            } else {
                control.set_keyboard_shortcut(shortcut);
                if enabled {
                    control.add_action(Action::Click);
                } else {
                    control.set_disabled();
                }
            }
            if index == 1 {
                if let Some(tree) = worktree.selected_worktree() {
                    control.set_description(tree.path.display().to_string());
                } else if let Some(error) = &worktree.discovery_error {
                    control.set_description(error);
                }
            }
            let id = if index == 1
                && let Some(tree) = worktree.selected_worktree()
            {
                controls.register_worktree(worktree.session(), &tree.path)
            } else {
                NodeId(branch.0 + 3 + index as u64)
            };
            node.push_child(id);
            nodes.push((id, control));
        }
    }
    let (cancel_rect, create_rect) = worktree_button_rects(modal, scale);
    for (button_id, name, enabled, rect) in [
        (cancel, "Cancel", true, cancel_rect),
        (create, "Create", state.can_create_worktree(), create_rect),
    ] {
        let mut button = named(Role::Button, name);
        button.set_bounds(bounds(rect));
        if enabled {
            button.add_action(Action::Click);
        } else {
            button.set_disabled();
        }
        node.push_child(button_id);
        nodes.push((button_id, button));
    }
    if state.worktree_modal.missing_branch() {
        let mut alert = named(Role::Alert, "Enter a branch name");
        alert.set_live(Live::Assertive);
        node.push_child(VALIDATION);
        nodes.push((VALIDATION, alert));
    }
    focus
}
