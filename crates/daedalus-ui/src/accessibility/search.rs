use super::{TerminalControls, bounds, editable_field, named};
use accesskit::{Action, ActionData, ActionRequest, Live, Node, NodeId, Role, TreeId};
use daedalus_ui::input::{UiAction, filter_modal_text};
use daedalus_ui::layout::{Rect, overlays::search_control_rect};
use daedalus_ui::state::{AppState, SearchControl};

fn control_id(base: NodeId, control: SearchControl) -> NodeId {
    NodeId(
        base.0
            + match control {
                SearchControl::Previous => 0,
                SearchControl::Next => 1,
                SearchControl::MatchCase => 2,
                SearchControl::Query => 3,
                SearchControl::Submit => 6,
                SearchControl::Close => 7,
            },
    )
}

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
    for control in SearchControl::ORDER {
        let mut node = match control {
            SearchControl::Query => {
                let mut query = editable_field(
                    "Search query",
                    &search.query,
                    NodeId(base.0 + 4),
                    search.selection(),
                    nodes,
                );
                query.clear_required();
                query.set_placeholder("Find in terminal");
                query
            }
            SearchControl::MatchCase => {
                let mut toggle = named(Role::CheckBox, "Match case");
                toggle.set_toggled(search.case_sensitive.into());
                toggle.set_keyboard_shortcut("F4");
                toggle
            }
            _ => {
                let (label, shortcut) = match control {
                    SearchControl::Submit => ("Search terminal", None),
                    SearchControl::Previous => ("Previous match", Some("Shift+Enter")),
                    SearchControl::Next if search.error.is_some() => {
                        ("Retry search", Some("Enter"))
                    }
                    SearchControl::Next => ("Next match", Some("Enter")),
                    SearchControl::Close => ("Close Find", Some("Escape")),
                    _ => unreachable!("query and match case handled above"),
                };
                let mut button = named(Role::Button, label);
                if let Some(shortcut) = shortcut {
                    button.set_keyboard_shortcut(shortcut);
                }
                button
            }
        };
        if search.control_enabled(control) {
            node.add_action(Action::Focus);
            if control.activation().is_some() {
                node.add_action(Action::Click);
            }
        } else {
            node.set_disabled();
        }
        if let Some(bar) = bar {
            node.set_bounds(bounds(search_control_rect(bar, control)));
        }
        let id = control_id(base, control);
        search_node.push_child(id);
        nodes.push((id, node));
    }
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
    control_id(base, search.focused_control())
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
    let base = controls.modal_ids.search_base(search.session())?;
    let control = SearchControl::ORDER.into_iter().find(|&control| {
        control_id(base, control) == request.target_node && search.control_enabled(control)
    })?;
    match (request.action, request.data.as_ref()) {
        (Action::Focus, _) => Some(UiAction::SearchFocusControl(control)),
        (Action::Click, _) => control.activation(),
        (Action::SetValue, Some(ActionData::Value(text))) if control == SearchControl::Query => {
            let query = filter_modal_text(text, true).unwrap_or_default();
            Some(UiAction::SearchSetQuery(query))
        }
        _ => None,
    }
}
