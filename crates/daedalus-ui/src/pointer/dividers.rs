use daedalus_proto::WorkspaceId;
use daedalus_ui::layout::{Divider, DividerChange, DividerGeometry, WorkspaceLayout};
use winit::keyboard::{Key, ModifiersState, NamedKey, PhysicalKey};

use super::DaedalusApp;

#[derive(Clone, Copy)]
pub(super) struct DividerDrag {
    pub(super) divider: Divider,
    pub(super) workspace: WorkspaceId,
    origin: f32,
    extent: f32,
    offset: f32,
    initial: f32,
    task: Option<TaskDrag>,
}

#[derive(Clone, Copy)]
struct TaskDrag {
    revision: u64,
    navigation: u64,
    percent: u16,
}

impl super::PointerState {
    pub(crate) fn task_preview(&self) -> Option<(Divider, u16)> {
        let drag = self.divider_drag?;
        Some((drag.divider, drag.task?.percent))
    }
}

pub(super) fn divider_at(
    layout: &WorkspaceLayout,
    x: f32,
    y: f32,
    scale: f32,
) -> Option<DividerGeometry> {
    layout
        .dividers(scale)
        .into_iter()
        .find(|handle| handle.bounds.contains(x, y))
}

impl DividerDrag {
    pub(super) fn new(
        handle: DividerGeometry,
        workspace: WorkspaceId,
        x: f32,
        y: f32,
        initial: f32,
    ) -> Self {
        let pointer = if handle.divider.is_column() { x } else { y };
        Self {
            divider: handle.divider,
            workspace,
            origin: handle.origin,
            extent: handle.extent,
            offset: handle.center - pointer,
            initial,
            task: None,
        }
    }
}

impl DaedalusApp {
    pub(super) fn begin_divider(
        &mut self,
        handle: DividerGeometry,
        workspace: WorkspaceId,
        x: f32,
        y: f32,
    ) {
        let initial = if matches!(handle.divider, Divider::Task { .. }) {
            if handle.extent <= 0. {
                return;
            }
            (handle.center - handle.origin) / handle.extent
        } else {
            self.claim_visible_terminal_sizes();
            self.pointer.splits.fraction(handle.divider)
        };
        let mut drag = DividerDrag::new(handle, workspace, x, y, initial);
        if matches!(handle.divider, Divider::Task { .. }) {
            let Some(tasks) = self.state.tasks() else {
                return;
            };
            drag.task = Some(TaskDrag {
                revision: tasks.revision,
                navigation: self.state.terminal_navigation(),
                percent: (initial * 100.).round() as u16,
            });
        }
        self.pointer.divider_drag = Some(drag);
    }

    pub(super) fn finish_task_drag(&mut self) {
        let Some(drag) = self.pointer.divider_drag else {
            return;
        };
        let Some(task) = drag.task else {
            return;
        };
        self.pointer.divider_drag = None;
        if self
            .state
            .launch_selection_is_current(drag.workspace, task.navigation)
            && self
                .state
                .tasks()
                .is_some_and(|t| t.revision == task.revision)
            && task.percent != (drag.initial * 100.).round() as u16
        {
            self.resize_task(drag.divider, DividerChange::Percent(task.percent as u8));
        }
        self.request_redraw();
    }

    pub(crate) fn sync_divider_layout(&mut self) {
        if (self.state.focused_divider().is_some() || self.pointer.dragging_divider())
            && let Some(layout) = self.compute_current_layout()
        {
            self.reconcile_dividers(&layout);
        }
    }

    pub(crate) fn cancel_divider_drag(&mut self) {
        if let Some(drag) = self.pointer.divider_drag.take() {
            if drag.task.is_none() {
                self.pointer.splits.move_divider(drag.divider, drag.initial);
            }
            self.request_redraw();
        }
    }

    pub(crate) fn reconcile_dividers(&mut self, layout: &WorkspaceLayout) {
        self.cancel_divider_drag();
        self.state.reconcile_divider_focus(layout);
    }

    pub(crate) fn focus_divider(&mut self, divider: Option<Divider>) {
        self.state.focus_divider(divider);
        self.state.agent_board.focused = None;
        self.state.recap.keyboard_row = None;
        self.request_redraw();
    }

    pub(crate) fn resize_divider(&mut self, divider: Divider, change: DividerChange) {
        self.focus_divider(Some(divider));
        if matches!(divider, Divider::Task { .. }) {
            self.cancel_divider_drag();
            return self.resize_task(divider, change);
        }
        self.prepare_active_workbench_layout();
        self.pointer.splits.adjust_divider(divider, change);
        self.claim_visible_terminal_sizes();
        self.schedule_resize_flush();
        self.save_workbench_layout();
    }

    pub(crate) fn handle_divider_key(
        &mut self,
        physical: PhysicalKey,
        key: &Key,
        repeat: bool,
    ) -> bool {
        use NamedKey::*;
        if self.pointer.dragging_divider() && matches!(key, Key::Named(Escape)) {
            self.cancel_divider_drag();
            self.focus_divider(None);
            self.key_repeats.suppress(physical);
            return true;
        }
        let cycle = matches!(key, Key::Named(F6))
            && self.modifiers.difference(ModifiersState::SHIFT).is_empty();
        let current = self.state.focused_divider();
        if (!cycle && current.is_none()) || self.state.active_workspace_id.is_none() {
            return false;
        }
        let Some(metrics) = self.viewport_metrics() else {
            return false;
        };
        let layout = self.layout_for(metrics);
        let handles = layout.dividers(metrics.scale_factor);
        if cycle && !handles.is_empty() {
            self.key_repeats.suppress(physical);
            if repeat {
                return true;
            }
            let reverse = self.modifiers.shift_key();
            let index = current
                .and_then(|divider| handles.iter().position(|handle| handle.divider == divider));
            let next = match (index, reverse) {
                (None, false) => handles.first(),
                (None, true) => handles.last(),
                (Some(index), false) => handles.get(index + 1),
                (Some(index), true) => index.checked_sub(1).and_then(|index| handles.get(index)),
            };
            self.focus_divider(next.map(|handle| handle.divider));
            return true;
        }
        let Some(divider) =
            current.filter(|divider| handles.iter().any(|handle| handle.divider == *divider))
        else {
            self.state.clear_divider_focus();
            return false;
        };
        let change = match key {
            Key::Named(ArrowLeft) if divider.is_column() => Some(DividerChange::Decrease),
            Key::Named(ArrowRight) if divider.is_column() => Some(DividerChange::Increase),
            Key::Named(ArrowUp) if !divider.is_column() => Some(DividerChange::Decrease),
            Key::Named(ArrowDown) if !divider.is_column() => Some(DividerChange::Increase),
            Key::Named(Home) => Some(DividerChange::Minimum),
            Key::Named(End) => Some(DividerChange::Maximum),
            Key::Named(Escape) => {
                self.focus_divider(None);
                self.key_repeats.suppress(physical);
                return true;
            }
            _ => None,
        };
        if let Some(change) = change.filter(|_| self.modifiers.is_empty()) {
            self.resize_divider(divider, change);
            return true;
        }
        self.focus_divider(None);
        false
    }

    pub(super) fn drag_divider(&mut self, x: f32, y: f32) -> bool {
        let Some(drag) = self.pointer.divider_drag else {
            return false;
        };
        if self.state.active_workspace_id != Some(drag.workspace) {
            self.cancel_divider_drag();
            return false;
        }
        let coordinate = if drag.divider.is_column() { x } else { y };
        if drag.extent > 0. {
            let fraction = (coordinate + drag.offset - drag.origin) / drag.extent;
            if let Some(task) = self
                .pointer
                .divider_drag
                .as_mut()
                .and_then(|d| d.task.as_mut())
            {
                task.percent = (fraction * 100.).round().clamp(15., 85.) as u16;
            } else {
                self.pointer.splits.move_divider(drag.divider, fraction);
                self.schedule_resize_flush();
            }
            self.request_redraw();
        }
        true
    }
}
