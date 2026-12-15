use super::{DaedalusApp, HitTarget, ViewportMetrics, hit_test};
use daedalus_proto::WorkspaceId;
use uuid::Uuid;
use winit::keyboard::{Key, ModifiersState, NamedKey};

#[derive(PartialEq)]
enum Order {
    Tasks(WorkspaceId, u64),
    Workspaces(WorkspaceId, Vec<WorkspaceId>),
}

pub(super) struct OrderDrag {
    scope: Order,
    source: HitTarget,
    navigation: u64,
    metrics: ViewportMetrics,
}

impl DaedalusApp {
    fn order_scope(&self, target: HitTarget) -> Option<Order> {
        match target {
            HitTarget::TaskTab(Some(_)) => Some(Order::Tasks(
                self.state.active_workspace_id?,
                self.state.tasks()?.revision,
            )),
            HitTarget::SidebarWorkspace(i) => Some(Order::Workspaces(
                self.state.workspaces.get(i)?.id,
                self.state
                    .workspaces_in_sidebar_order()
                    .into_iter()
                    .map(|ws| ws.id)
                    .collect(),
            )),
            _ => None,
        }
    }

    pub(super) fn begin_order_drag(&mut self, source: HitTarget, metrics: ViewportMetrics) -> bool {
        self.pointer.order_drag = self.order_scope(source).map(|scope| OrderDrag {
            scope,
            source,
            navigation: self.state.terminal_navigation(),
            metrics,
        });
        self.pointer.order_drag.is_some()
    }

    pub(super) fn finish_order_drag(&mut self) {
        let Some(drag) = self.pointer.order_drag.take() else {
            return;
        };
        if self.state.active_overlay().is_some()
            || drag.navigation != self.state.terminal_navigation()
            || self.order_scope(drag.source) != Some(drag.scope)
        {
            return;
        }
        let metrics = self.viewport_metrics().unwrap_or(drag.metrics);
        let layout = self.layout_for(metrics);
        let (x, y) = self.pointer.position;
        let target = hit_test(
            &layout,
            self.state.workspaces.len(),
            metrics.scale_factor,
            metrics.cell.0,
            metrics.cell.1,
            x,
            y,
        );
        if target == drag.source {
            self.activate_hit_target(&layout, target);
            return;
        }
        match (drag.source, target) {
            (HitTarget::TaskTab(Some(item)), HitTarget::TaskTab(Some(dest))) => {
                let order = self.task_order();
                if let Some(to) = order.iter().position(|id| *id == dest) {
                    self.move_task_before(item, anchor(&order, item, to));
                }
            }
            (HitTarget::SidebarWorkspace(i), HitTarget::SidebarWorkspace(j)) => {
                let item = self.state.workspaces[i].id;
                let dest = self.state.workspaces[j].id;
                let order = self.state.workspace_group_order(item);
                if let Some(to) = order.iter().position(|id| *id == dest.0) {
                    self.state
                        .move_workspace_before(item, anchor(&order, item.0, to).map(WorkspaceId));
                    self.request_redraw();
                }
            }
            _ => {}
        }
    }

    pub(crate) fn handle_order_key(&mut self, key: &Key, repeat: bool) -> bool {
        if self.modifiers != (ModifiersState::ALT | ModifiersState::SHIFT) {
            return false;
        }
        let (task, delta) = match key {
            Key::Named(NamedKey::ArrowLeft) => (true, -1),
            Key::Named(NamedKey::ArrowRight) => (true, 1),
            Key::Named(NamedKey::ArrowUp) => (false, -1),
            Key::Named(NamedKey::ArrowDown) => (false, 1),
            _ => return false,
        };
        if repeat {
            return true;
        }
        if task {
            if let Some(tab) = self.state.task() {
                let order = self.task_order();
                if let Some(to) = adjacent(&order, tab.id, delta) {
                    self.move_task_before(tab.id, anchor(&order, tab.id, to));
                }
            }
        } else if let Some(item) = self.state.active_workspace_id {
            let order = self.state.workspace_group_order(item);
            if let Some(to) = adjacent(&order, item.0, delta) {
                self.state
                    .move_workspace_before(item, anchor(&order, item.0, to).map(WorkspaceId));
                self.reveal_active_workspace();
                self.request_redraw();
            }
        }
        true
    }
}

fn adjacent(order: &[Uuid], item: Uuid, delta: isize) -> Option<usize> {
    order
        .iter()
        .position(|id| *id == item)?
        .checked_add_signed(delta)
        .filter(|to| *to < order.len())
}

// Dropping on a later slot inserts after its current occupant.
fn anchor(order: &[Uuid], item: Uuid, to: usize) -> Option<Uuid> {
    order
        .get(to + usize::from(order[..to].contains(&item)))
        .copied()
}
