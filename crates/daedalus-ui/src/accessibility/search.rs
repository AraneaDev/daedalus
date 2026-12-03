use super::{TerminalControls, bounds, editable_field, named};
use accesskit::{Action, ActionData, ActionRequest, Live, Node, NodeId, Role, TreeId};
use daedalus_ui::input::{UiAction, filter_modal_text};
use daedalus_ui::layout::{
    Rect,
    overlays::{search_controls, search_query_rect, search_submit_rect},
};
use daedalus_ui::state::AppState;

pub(super) fn append(
    state: &AppState,
    search_node: &mut Node,
    nodes: &mut Vec<(NodeId, Node)>,
    bar: Option<Rect>,
    rendered_cols: Option<u16>,
    controls: &mut TerminalControls,
) -> NodeId {
    let search = state.search.as_ref().expect("active search");
    if let Some(bar) = bar {
        search_node.set_bounds(bounds(bar));
    }
    let base = controls.register_search(search.session());
    let rectangles = bar.map(search_controls);
    for (index, (label, shortcut)) in [
        ("Previous match", "Shift+Enter"),
        ("Next match", "Enter"),
        ("Match case", "F4"),
    ]
    .into_iter()
    .enumerate()
    {
        let is_case = index == 2;
        let mut control = named(
            if is_case {
                Role::CheckBox
            } else {
                Role::Button
            },
            label,
        );
        control.set_keyboard_shortcut(shortcut);
        if let Some(rectangles) = rectangles {
            control.set_bounds(bounds(rectangles[index]));
        }
        if is_case {
            control.set_toggled(search.case_sensitive.into());
        }
        if is_case || !search.matches.is_empty() || (index == 1 && search.error.is_some()) {
            control.add_action(Action::Click);
        } else {
            control.set_disabled();
        }
        let id = NodeId(base.0 + index as u64);
        search_node.push_child(id);
        nodes.push((id, control));
    }
    let query_id = NodeId(base.0 + 3);
    let mut query = editable_field(
        "Search query",
        &search.query,
        NodeId(base.0 + 4),
        search.selection(),
        nodes,
    );
    query.clear_required();
    query.add_action(Action::Focus);
    query.set_placeholder("Find in terminal");
    if let Some(bar) = bar {
        query.set_bounds(bounds(search_query_rect(bar)));
    }
    let submit_id = NodeId(base.0 + 6);
    let mut submit = named(Role::Button, "Search terminal");
    if let Some(bar) = bar {
        submit.set_bounds(bounds(search_submit_rect(bar)));
    }
    if search.query.is_empty() {
        submit.set_disabled();
    } else {
        submit.add_action(Action::Click);
    }
    let children: Vec<_> = [query_id, submit_id]
        .into_iter()
        .chain(search_node.children().iter().copied())
        .collect();
    search_node.set_children(children);
    nodes.push((query_id, query));
    nodes.push((submit_id, submit));
    if let Some(label) = search.status_label(rendered_cols) {
        let mut status = named(Role::Status, label);
        status.set_live(Live::Polite);
        if let Some(error) = &search.error {
            status.set_description(error);
        } else if search.match_is_past_visible_columns(rendered_cols) {
            let counter = search.result_label().unwrap_or_default();
            status.set_description(format!(
                "Match is to the right of the visible terminal columns. {counter}"
            ));
        }
        let id = NodeId(base.0 + 5);
        search_node.push_child(id);
        nodes.push((id, status));
    }
    query_id
}

pub(super) fn action(
    state: &AppState,
    request: &ActionRequest,
    controls: &TerminalControls,
) -> Option<UiAction> {
    if request.target_tree != TreeId::ROOT {
        return None;
    }
    let search = state.search.as_ref()?;
    let base = controls.search_base(search.session())?;
    let control = request.target_node.0.checked_sub(base.0)?;
    if control == 3 {
        return match (request.action, request.data.as_ref()) {
            (Action::Focus, _) => Some(UiAction::Ignore),
            (Action::SetValue, Some(ActionData::Value(text))) => {
                let query = filter_modal_text(text, true).unwrap_or_default();
                Some(UiAction::SearchSetQuery(query))
            }
            _ => None,
        };
    }
    if request.action != Action::Click {
        return None;
    }
    match control {
        0 if !search.matches.is_empty() => Some(UiAction::SearchPrev),
        1 if !search.matches.is_empty() || search.error.is_some() => Some(UiAction::SearchNext),
        2 => Some(UiAction::SearchToggleCase),
        6 if !search.query.is_empty() => Some(UiAction::SearchSubmit),
        _ => None,
    }
}
