use super::{bounds, named, terminals::next_control_group};
use accesskit::{Action, ActionRequest, Node, NodeId, Role, TreeId};
use daedalus_proto::WorkspaceId;
use daedalus_ui::{layout::Rect, recap::RecapEntry, state::AppState};

#[derive(Default)]
pub(crate) struct RecapControls {
    workspace: Option<WorkspaceId>,
    rows: Vec<(NodeId, Rect, RecapEntry)>,
}

impl RecapControls {
    pub(super) fn register(
        &mut self,
        state: &AppState,
        painted: &[(Rect, RecapEntry)],
        serial: &mut u64,
    ) {
        if self.workspace != state.active_workspace_id {
            self.rows.clear();
            self.workspace = state.active_workspace_id;
        }
        if state.has_input_overlay() || daedalus_ui::agent_board::is_visible(state) {
            self.rows.clear();
            return;
        }
        self.rows = painted
            .iter()
            .enumerate()
            .map(|(index, (rect, row))| {
                let id = self
                    .rows
                    .get(index)
                    .filter(|(_, _, previous)| previous == row)
                    .map_or_else(|| next_control_group(serial), |(id, _, _)| *id);
                (id, *rect, row.clone())
            })
            .collect();
    }

    pub(super) fn append(
        &self,
        state: &AppState,
        parent: &mut Node,
        nodes: &mut Vec<(NodeId, Node)>,
    ) -> Option<NodeId> {
        if self.workspace != state.active_workspace_id {
            return None;
        }
        let mut focus = None;
        for (id, rect, row) in &self.rows {
            if state.recap_row_target(row).is_none() {
                continue;
            }
            let mut button = named(Role::Button, &row.label);
            button.set_bounds(bounds(*rect));
            button.add_action(Action::Focus);
            button.add_action(Action::Click);
            if state.recap.keyboard_row.as_ref() == Some(row) {
                focus = Some(*id);
            }
            parent.push_child(*id);
            nodes.push((*id, button));
        }
        focus
    }

    pub(crate) fn action(&self, state: &AppState, request: &ActionRequest) -> Option<RecapEntry> {
        if request.target_tree != TreeId::ROOT
            || !matches!(request.action, Action::Focus | Action::Click)
            || self.workspace != state.active_workspace_id
            || state.has_input_overlay()
            || daedalus_ui::agent_board::is_visible(state)
        {
            return None;
        }
        let (_, _, row) = self
            .rows
            .iter()
            .find(|(id, _, _)| *id == request.target_node)?;
        state.recap_row_target(row)?;
        Some(row.clone())
    }
}
