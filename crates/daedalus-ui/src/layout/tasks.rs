use super::{
    HitTarget, LayoutInput, LayoutMetrics, Rect, WorkspaceLayout, build_pane_rect,
    resolve_workbench_canvas,
};
use crate::state::AppState;
use daedalus_proto::{
    PaneRole,
    task_tree::{Axis, SplitNode},
};

#[derive(Debug, Clone, PartialEq)]
pub struct TaskTab {
    pub rect: Rect,
    pub target: HitTarget,
    pub label: String,
    pub selected: bool,
}

impl WorkspaceLayout {
    pub fn place_task_tabs(&mut self, state: &AppState, strip: Rect, scale: f32) {
        let Some(tasks) = state.tasks() else { return };
        let menu = strip.width.min(106. * scale);
        self.task_tabs.push(TaskTab {
            rect: Rect::new(strip.x, strip.y, menu, strip.height),
            target: HitTarget::TaskMenu,
            label: "Tasks  ▾".into(),
            selected: false,
        });
        let available = strip.width - menu;
        let capacity = ((available / (105. * scale)).floor() as usize)
            .max(1)
            .min(tasks.tabs.len() + 1);
        let width = (available / capacity as f32).min(168. * scale);
        let selected = state
            .task()
            .and_then(|task| tasks.tabs.iter().position(|tab| tab.id == task.id))
            .map_or(0, |i| i + 1);
        let start = (selected + 1).saturating_sub(capacity);
        for i in start..start + capacity {
            let tab = i.checked_sub(1).map(|i| &tasks.tabs[i]);
            self.task_tabs.push(TaskTab {
                rect: Rect::new(
                    strip.x + menu + (i - start) as f32 * width,
                    strip.y,
                    width,
                    strip.height,
                ),
                target: HitTarget::TaskTab(tab.map(|t| t.id)),
                label: tab.map_or_else(|| "Workspace".into(), |t| t.name.clone()),
                selected: i == selected,
            });
        }
    }

    pub fn place_task_panes(&mut self, state: &AppState, input: &LayoutInput) {
        let Some(task) = state.task().filter(|_| !input.zoomed) else {
            return;
        };
        self.task_split = true;
        self.stacked = task.vertical;
        let metrics = LayoutMetrics::for_scale(input.scale_factor);
        let bounds = resolve_workbench_canvas(input, &metrics).bounds;
        let visible = state.task_positions();
        if let Some(tree) = state
            .task_tree()
            .and_then(|tree| tree.map_leaves(&|id| visible.contains(&id).then_some(id)))
        {
            let mut regions = Vec::new();
            tree_regions(&tree, bounds, &mut regions);
            self.panes.clear();
            for (position, outer) in [PaneRole::Agent, PaneRole::Service, PaneRole::Runner]
                .into_iter()
                .zip(regions)
            {
                let (role, failed) = state.pane_at(position).map_or((position, false), |p| {
                    (p.summary.role, p.summary.has_failure_trace)
                });
                self.panes.push(build_pane_rect(
                    position, outer, &metrics, input, role, failed,
                ));
            }
            return;
        }
        let count = visible.len().max(1);
        let total = if task.vertical {
            bounds.height
        } else {
            bounds.width
        };
        let first = if count == 1 {
            total
        } else {
            total * f32::from(task.ratio.clamp(15, 85)) / 100.
        };
        let rest = (total - first) / (count - 1).max(1) as f32;
        let mut start = 0.;
        self.panes.clear();
        for position in [PaneRole::Agent, PaneRole::Service, PaneRole::Runner]
            .into_iter()
            .take(count)
        {
            let size = if position == PaneRole::Agent {
                first
            } else {
                rest
            };
            let outer = if task.vertical {
                Rect::new(bounds.x, bounds.y + start, bounds.width, size)
            } else {
                Rect::new(bounds.x + start, bounds.y, size, bounds.height)
            };
            let (role, failed) = state.pane_at(position).map_or((position, false), |p| {
                (p.summary.role, p.summary.has_failure_trace)
            });
            self.panes.push(build_pane_rect(
                position, outer, &metrics, input, role, failed,
            ));
            start += size;
        }
    }
}

// Projection and screen positions both follow depth-first leaf order.
fn tree_regions(node: &SplitNode, bounds: Rect, regions: &mut Vec<Rect>) {
    let SplitNode::Split {
        axis,
        ratio,
        first,
        second,
    } = node
    else {
        regions.push(bounds);
        return;
    };
    let fraction = f32::from(*ratio) / 100.;
    let (mut a, mut b) = (bounds, bounds);
    match axis {
        Axis::Horizontal => {
            a.width *= fraction;
            b.x += a.width;
            b.width -= a.width;
        }
        Axis::Vertical => {
            a.height *= fraction;
            b.y += a.height;
            b.height -= a.height;
        }
    }
    tree_regions(first, a, regions);
    tree_regions(second, b, regions);
}
