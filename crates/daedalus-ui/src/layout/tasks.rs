use super::{
    Divider, DividerGeometry, HitTarget, LayoutInput, LayoutMetrics, Rect, WorkspaceLayout,
    build_pane_rect, resolve_workbench_canvas, types::SplitPath,
};
use crate::state::AppState;
use daedalus_proto::{
    PaneRole,
    task_tree::{Axis, SplitNode, from_flat},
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
        let visible: Vec<_> = tasks
            .tabs
            .iter()
            .filter(|tab| !state.hidden_task(tab.id))
            .collect();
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
            .min(visible.len() + 1);
        let width = (available / capacity as f32).min(168. * scale);
        let selected = state
            .task()
            .and_then(|task| visible.iter().position(|tab| tab.id == task.id))
            .map_or(0, |i| i + 1);
        let start = (selected + 1).saturating_sub(capacity);
        for i in start..start + capacity {
            let tab = i.checked_sub(1).map(|i| visible[i]);
            self.task_tabs.push(TaskTab {
                rect: Rect::new(
                    strip.x + menu + (i - start) as f32 * width,
                    strip.y,
                    width,
                    strip.height,
                ),
                target: HitTarget::TaskTab(tab.map(|t| t.id)),
                label: tab.map_or_else(|| "Workspace".into(), |t| state.task_title(t)),
                selected: i == selected,
            });
        }
    }

    pub fn place_task_panes(
        &mut self,
        state: &AppState,
        input: &LayoutInput,
        preview: Option<(Divider, u16)>,
    ) {
        let Some(task) = state.task().filter(|_| !input.zoomed) else {
            return;
        };
        self.task_split = true;
        self.stacked = task.vertical;
        let metrics = LayoutMetrics::for_scale(input.scale_factor);
        let bounds = resolve_workbench_canvas(input, &metrics).bounds;
        let visible = state.task_positions();
        let mut regions = Vec::new();
        let flat;
        let tree = if let Some(root) = state.task_tree() {
            root
        } else {
            // Flat tabs divide only the visible positions, regardless of scroll.
            let mut shown = task.clone();
            shown.panes = visible.clone();
            let Some(root) = from_flat(&shown) else {
                self.panes.clear();
                return;
            };
            flat = root;
            &flat
        };
        let mut placement = Placement {
            task: task.id,
            visible: &visible,
            regions: &mut regions,
            handles: &mut self.task_dividers,
            preview,
            reach: 5. * input.scale_factor,
            enabled: state.task_views.trees_supported,
            root_only: state.task_tree().is_none() && visible != task.panes,
        };
        placement.visit(tree, bounds, SplitPath::default());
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
    }
}

impl LayoutInput {
    /// Measure the new Agent shell with the same canvas, gutters and footer as the live view.
    pub fn last_task_pane_size(
        &self,
        tab: &daedalus_proto::actions_v2::TerminalTask,
        root: &SplitNode,
    ) -> Option<(u16, u16)> {
        let metrics = LayoutMetrics::for_scale(self.scale_factor);
        let bounds = resolve_workbench_canvas(self, &metrics).bounds;
        let mut regions = Vec::new();
        Placement {
            task: tab.id,
            visible: &tab.panes,
            regions: &mut regions,
            handles: &mut Vec::new(),
            preview: None,
            reach: 0.,
            enabled: false,
            root_only: false,
        }
        .visit(root, bounds, SplitPath::default());
        let position = [PaneRole::Agent, PaneRole::Service, PaneRole::Runner]
            .get(regions.len().checked_sub(1)?)?;
        let mut pane = build_pane_rect(
            *position,
            regions.pop()?,
            &metrics,
            self,
            PaneRole::Agent,
            false,
        );
        pane.reserve_terminal_footer(self.scale_factor, (self.cell_w, self.cell_h));
        Some((pane.cols, pane.rows))
    }
}

struct Placement<'a> {
    task: uuid::Uuid,
    visible: &'a [daedalus_proto::PaneId],
    regions: &'a mut Vec<Rect>,
    handles: &'a mut Vec<DividerGeometry>,
    preview: Option<(Divider, u16)>,
    reach: f32,
    enabled: bool,
    root_only: bool,
}

impl Placement<'_> {
    fn shown(&self, node: &SplitNode) -> bool {
        match node {
            SplitNode::Leaf(id) => self.visible.contains(id),
            SplitNode::Split { first, second, .. } => self.shown(first) || self.shown(second),
        }
    }

    // Promote hidden siblings for display but retain the full path for edits.
    fn visit(&mut self, node: &SplitNode, bounds: Rect, path: SplitPath) {
        let SplitNode::Split {
            axis,
            ratio,
            first,
            second,
        } = node
        else {
            self.regions.push(bounds);
            return;
        };
        if !self.shown(first) {
            return self.visit(second, bounds, path.child(true));
        }
        if !self.shown(second) {
            return self.visit(first, bounds, path.child(false));
        }
        let divider = Divider::Task {
            task: self.task,
            axis: *axis,
            path,
        };
        let ratio = self
            .preview
            .filter(|(d, _)| *d == divider)
            .map_or(*ratio, |(_, v)| v);
        let fraction = f32::from(ratio) / 100.;
        let (mut a, mut b) = (bounds, bounds);
        let reach = self.reach;
        let (center, origin, extent, hit) = match axis {
            Axis::Horizontal => {
                a.width *= fraction;
                b.x += a.width;
                b.width -= a.width;
                (
                    b.x,
                    bounds.x,
                    bounds.width,
                    Rect::new(b.x - reach, b.y, 2. * reach, b.height),
                )
            }
            Axis::Vertical => {
                a.height *= fraction;
                b.y += a.height;
                b.height -= a.height;
                (
                    b.y,
                    bounds.y,
                    bounds.height,
                    Rect::new(b.x, b.y - reach, b.width, 2. * reach),
                )
            }
        };
        if self.enabled && (!self.root_only || path.steps().is_empty()) {
            self.handles.push(DividerGeometry {
                divider,
                bounds: hit,
                origin,
                extent,
                center,
            });
        }
        self.visit(first, a, path.child(false));
        self.visit(second, b, path.child(true));
    }
}
