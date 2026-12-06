use std::collections::HashMap;

use super::{bounds, named, next_control_group};
use accesskit::{Action, Node, NodeId, Role};
use daedalus_proto::WorkspaceId;
use daedalus_ui::layout::footer::WidgetFooterCellKind;
use daedalus_ui::layout::{HitTarget, Rect, WorkspaceLayout};
use daedalus_ui::state::AppState;

#[derive(Debug, Eq, Hash, PartialEq)]
struct WidgetCellId {
    workspace: WorkspaceId,
    revision: u64,
    widget: String,
    index: usize,
}

/// Pinned widget buttons, their footer cells and the "More widgets" button.
#[derive(Default)]
pub(crate) struct WidgetFooterControls {
    widgets: HashMap<(WorkspaceId, String), NodeId>,
    widget_cells: HashMap<WidgetCellId, NodeId>,
    more_widgets: Option<(WorkspaceId, NodeId)>,
}

impl WidgetFooterControls {
    pub(super) fn append_widgets(
        &mut self,
        state: &AppState,
        root: &mut Node,
        nodes: &mut Vec<(NodeId, Node)>,
        layout: Option<&WorkspaceLayout>,
        serial: &mut u64,
    ) {
        let mut old_cells = std::mem::take(&mut self.widget_cells);
        let old_more = self.more_widgets.take();
        let Some((workspace, stored)) = &state.workbench else {
            return;
        };
        if state.active_workspace_id != Some(*workspace) || stored.revision == 0 {
            return;
        }
        self.widgets.retain(|(id, widget), _| {
            *id == *workspace
                && stored
                    .document
                    .widgets
                    .iter()
                    .any(|candidate| &candidate.id == widget)
        });
        for (index, widget) in stored.document.widgets.iter().enumerate() {
            let slot = layout.and_then(|layout| {
                layout
                    .widget_buttons
                    .iter()
                    .find_map(|(slot, rect)| (*slot == Some(index)).then_some(*rect))
            });
            if !widget.pinned || (layout.is_some() && slot.is_none()) {
                continue;
            }
            let node = *self
                .widgets
                .entry((*workspace, widget.id.clone()))
                .or_insert_with(|| next_control_group(serial));
            let definition = stored.document.widget_definition(widget);
            let action = definition
                .filter(|definition| definition.display.elements.is_empty())
                .and_then(|definition| definition.primary_action());
            let label = action.map_or_else(
                || format!("Open {} widget", widget.name),
                |action| action.label.clone(),
            );
            let mut control = named(Role::Button, label);
            if layout
                .and_then(|layout| layout.widget_row(Some(index)))
                .is_none()
            {
                let description = state
                    .widget_results
                    .iter()
                    .find(|snapshot| snapshot.id == widget.id)
                    .map_or_else(
                        || "No status".into(),
                        |snapshot| snapshot.result.status_text(),
                    );
                control.set_description(description);
            }
            if action.is_some() && state.widget_actions_pending() {
                control.set_disabled();
            } else {
                control.add_action(Action::Click);
            }
            if let Some((layout, rect)) = layout.zip(slot) {
                let mut control_rect = rect;
                let details = layout.widget_details_rect(index).map(|details| {
                    let id = NodeId(node.0 + 2);
                    let mut button = named(Role::Button, format!("Details for {}", widget.name));
                    button.set_bounds(bounds(details));
                    button.add_action(Action::Click);
                    nodes.push((id, button));
                    control_rect.width = details.x - rect.x;
                    id
                });
                control.set_bounds(bounds(control_rect));
                if let Some(row) = layout.widget_row(Some(index)) {
                    let mut group = named(Role::Group, &widget.name);
                    group.set_bounds(bounds(rect));
                    group.push_child(node);
                    nodes.push((node, control));
                    for (index, cell) in row.cells_in_reading_order() {
                        let key = WidgetCellId {
                            workspace: *workspace,
                            revision: stored.revision,
                            widget: widget.id.clone(),
                            index,
                        };
                        let cell_id = old_cells
                            .remove(&key)
                            .unwrap_or_else(|| next_control_group(serial));
                        self.widget_cells.insert(key, cell_id);
                        group.push_child(cell_id);
                        let mut cell_node = widget_cell_node(cell.bounds, &cell.text, cell.kind);
                        if cell.kind == WidgetFooterCellKind::Button
                            && state.widget_actions_pending()
                        {
                            cell_node.clear_actions();
                            cell_node.set_disabled();
                        }
                        nodes.push((cell_id, cell_node));
                    }
                    if let Some(details) = details {
                        group.push_child(details);
                    }
                    let group_id = NodeId(node.0 + 1);
                    root.push_child(group_id);
                    nodes.push((group_id, group));
                    continue;
                }
                if let Some(details) = details {
                    root.push_child(node);
                    nodes.push((node, control));
                    root.push_child(details);
                    continue;
                }
            }
            root.push_child(node);
            nodes.push((node, control));
        }
        if let Some((_, rect)) = layout.and_then(|layout| {
            layout
                .widget_buttons
                .iter()
                .find(|(index, _)| index.is_none())
        }) {
            let id = old_more
                .filter(|(id, _)| id == workspace)
                .map_or_else(|| next_control_group(serial), |(_, id)| id);
            self.more_widgets = Some((*workspace, id));
            let mut button = named(Role::Button, "More widgets");
            button.set_bounds(bounds(*rect));
            button.add_action(Action::Click);
            root.push_child(id);
            nodes.push((id, button));
        }
    }

    pub(crate) fn retire_widget_cells(&mut self) {
        self.widget_cells.clear();
        self.more_widgets = None;
    }

    /// Focus node for an output opener target other than a sidebar failed run.
    pub(super) fn output_opener_focus_node(
        &self,
        state: &AppState,
        target: HitTarget,
    ) -> Option<NodeId> {
        let (workspace, stored) = state.workbench.as_ref()?;
        match target {
            HitTarget::CustomWidget(None) => self
                .more_widgets
                .filter(|(id, _)| id == workspace)
                .map(|(_, node)| node),
            HitTarget::CustomWidget(Some(index)) => {
                let widget = stored.document.widgets.get(index)?;
                self.widgets.get(&(*workspace, widget.id.clone())).copied()
            }
            HitTarget::WidgetDetails(index) => {
                let widget = stored.document.widgets.get(index)?;
                let node = self.widgets.get(&(*workspace, widget.id.clone()))?;
                Some(NodeId(node.0 + 2))
            }
            HitTarget::WidgetElementAction { widget, element } => {
                let instance = stored.document.widgets.get(widget)?;
                self.widget_cells
                    .get(&WidgetCellId {
                        workspace: *workspace,
                        revision: stored.revision,
                        widget: instance.id.clone(),
                        index: element,
                    })
                    .copied()
            }
            _ => None,
        }
    }

    pub(super) fn widget_element_action(
        &self,
        state: &AppState,
        target: NodeId,
    ) -> Option<HitTarget> {
        if state.widget_actions_pending() {
            return None;
        }
        let (workspace, stored) = state.workbench.as_ref()?;
        let (key, _) = self.widget_cells.iter().find(|(_, id)| **id == target)?;
        if Some(*workspace) != state.active_workspace_id
            || key.workspace != *workspace
            || key.revision != stored.revision
        {
            return None;
        }
        let (widget, instance) = stored
            .document
            .widgets
            .iter()
            .enumerate()
            .find(|(_, widget)| widget.pinned && widget.id == key.widget)?;
        stored
            .document
            .widget_definition(instance)?
            .element_action(key.index)?;
        Some(HitTarget::WidgetElementAction {
            widget,
            element: key.index,
        })
    }

    pub(super) fn is_more_widgets(&self, state: &AppState, target: NodeId) -> bool {
        self.more_widgets.is_some_and(|(workspace, node)| {
            state.active_workspace_id == Some(workspace) && target == node
        })
    }

    pub(super) fn widget_node(&self, workspace: WorkspaceId, widget: &str) -> Option<NodeId> {
        self.widgets.get(&(workspace, widget.to_owned())).copied()
    }
}

pub(super) fn widget_cell_node(rect: Rect, text: &str, kind: WidgetFooterCellKind) -> Node {
    let mut node = match kind {
        WidgetFooterCellKind::Text
        | WidgetFooterCellKind::Counter
        | WidgetFooterCellKind::Progress { value: None, .. } => {
            let mut label = Node::new(Role::Label);
            label.set_value(text);
            label
        }
        WidgetFooterCellKind::Status(_) => named(Role::Status, text),
        WidgetFooterCellKind::Progress {
            value: Some(value),
            max,
        } => {
            let mut progress = named(Role::ProgressIndicator, text);
            let max = max as f64;
            progress.set_numeric_value(value.clamp(0., max));
            progress.set_min_numeric_value(0.);
            progress.set_max_numeric_value(max);
            progress
        }
        WidgetFooterCellKind::Button => {
            let mut button = named(Role::Button, text);
            button.add_action(Action::Click);
            button
        }
    };
    node.set_bounds(bounds(rect));
    node
}
