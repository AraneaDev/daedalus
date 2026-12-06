use super::{bounds, named, next_control_group};
use accesskit::{Action, Node, NodeId, Role};
use daedalus_proto::WorkspaceId;
use daedalus_ui::assignments::CargoPreset;
use daedalus_ui::layout::WorkspaceLayout;
use daedalus_ui::state::AppState;

/// Cargo preset buttons and the "Run tests" button of the active workspace.
#[derive(Default)]
pub(crate) struct CargoControls {
    run_tests: Option<(WorkspaceId, NodeId)>,
    cargo: Option<(WorkspaceId, NodeId, [bool; 2])>,
}

impl CargoControls {
    pub(super) fn append_cargo(
        &mut self,
        state: &AppState,
        workspace: &mut Node,
        nodes: &mut Vec<(NodeId, Node)>,
        geometry: Option<(&WorkspaceLayout, f32)>,
        serial: &mut u64,
    ) {
        let Some(id) = state.active_workspace_id else {
            self.cargo = None;
            return;
        };
        let base = self
            .cargo
            .filter(|(current, ..)| *current == id)
            .map_or_else(|| next_control_group(serial), |(_, base, _)| base);
        let mut visible = [false; 2];
        for (index, preset) in CargoPreset::ALL.into_iter().enumerate() {
            let rect = geometry.and_then(|(layout, scale)| {
                layout
                    .cargo_buttons(scale)
                    .find_map(|(kind, rect)| (preset == kind).then_some(rect))
            });
            if !state.cargo_preset_visible(preset) || (geometry.is_some() && rect.is_none()) {
                continue;
            }
            visible[index] = true;
            let node = NodeId(base.0 + index as u64);
            let mut button = named(Role::Button, preset.label());
            button.add_action(Action::Click);
            if let Some(rect) = rect {
                button.set_bounds(bounds(rect));
            }
            workspace.push_child(node);
            nodes.push((node, button));
        }
        self.cargo = Some((id, base, visible));
    }

    pub(super) fn cargo_preset(&self, state: &AppState, target: NodeId) -> Option<CargoPreset> {
        let (id, base, visible) = self.cargo?;
        if state.active_workspace_id != Some(id) {
            return None;
        }
        CargoPreset::ALL
            .into_iter()
            .enumerate()
            .find_map(|(index, preset)| {
                (visible[index]
                    && target == NodeId(base.0 + index as u64)
                    && state.cargo_preset_visible(preset))
                .then_some(preset)
            })
    }

    pub(super) fn append_run_tests(
        &mut self,
        state: &AppState,
        root: &mut Node,
        nodes: &mut Vec<(NodeId, Node)>,
        serial: &mut u64,
    ) {
        let Some(workspace) = state.active_test_workspace() else {
            self.run_tests = None;
            return;
        };
        if self.run_tests.is_none_or(|(id, _)| id != workspace) {
            self.run_tests = Some((workspace, next_control_group(serial)));
        }
        if let Some((_, node_id)) = self.run_tests {
            let mut button = named(Role::Button, "Run tests");
            button.add_action(Action::Click);
            root.push_child(node_id);
            nodes.push((node_id, button));
        }
    }

    pub(super) fn is_run_tests(&self, state: &AppState, node: NodeId) -> bool {
        self.run_tests
            .is_some_and(|(id, target)| target == node && state.active_test_workspace() == Some(id))
    }
}
