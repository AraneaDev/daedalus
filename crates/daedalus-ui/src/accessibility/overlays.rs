use super::{
    ACTIONS, CLOSE, CLOSE_TERMINAL, FAILURE_RECIPIENTS, LOCAL_ACTION, NEW_WORKSPACE, PICKER,
    SEARCH, SETTINGS, SETUP_REVIEW, TerminalControls, WORKTREE,
};
use super::{
    close_terminal, close_workspace, local_action, search, settings, setup_review, workspace_form,
    worktree,
};
use accesskit::{Node, NodeId};
use daedalus_ui::layout::Rect;
use daedalus_ui::state::AppState;

pub(super) fn append(
    state: &AppState,
    (id, mut node): (NodeId, Node),
    nodes: &mut Vec<(NodeId, Node)>,
    (width, height, scale): (f32, f32, f32),
    controls: &mut TerminalControls,
    search_geometry: (Option<Rect>, Option<u16>),
) -> NodeId {
    let focus = match id {
        LOCAL_ACTION => {
            local_action::append(state, &mut node, nodes, (width, height, scale), controls)
        }
        SETUP_REVIEW => setup_review::fields(
            &state.setup_review,
            &mut node,
            nodes,
            daedalus_ui::setup_review::modal_rect(width, height, scale),
            scale,
        ),
        SETTINGS => settings::fields(
            state,
            &mut node,
            nodes,
            state.settings.modal_rect(width, height, scale),
            scale,
        ),
        NEW_WORKSPACE => workspace_form::workspace_fields(
            &state.workspace_form,
            &mut node,
            nodes,
            state.workspace_form.modal_rect(width, height, scale),
        ),
        WORKTREE => {
            worktree::append_fields(state, &mut node, nodes, (width, height, scale), controls)
        }
        CLOSE => {
            close_workspace::append_fields(state, &mut node, nodes, width, height, scale, controls)
        }
        CLOSE_TERMINAL => {
            close_terminal::append(state, &mut node, nodes, (width, height, scale), controls)
        }
        FAILURE_RECIPIENTS | PICKER | ACTIONS => {
            controls.append_choices(state, id, &mut node, nodes, (width, height, scale))
        }
        SEARCH => search::append(
            state,
            &mut node,
            nodes,
            search_geometry.0,
            search_geometry.1,
            controls,
        ),
        _ => id,
    };
    nodes.push((id, node));
    focus
}
