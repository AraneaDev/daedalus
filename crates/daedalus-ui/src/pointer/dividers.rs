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
        }
    }
}

impl DaedalusApp {
    pub(crate) fn sync_divider_layout(&mut self) {
        if (self.state.focused_divider.is_some() || self.pointer.dragging_divider())
            && let Some(layout) = self.compute_current_layout()
        {
            self.reconcile_dividers(&layout);
        }
    }

    pub(crate) fn cancel_divider_drag(&mut self) {
        if let Some(drag) = self.pointer.divider_drag.take() {
            self.pointer.splits.move_divider(drag.divider, drag.initial);
        }
    }

    pub(crate) fn reconcile_dividers(&mut self, layout: &WorkspaceLayout) {
        self.cancel_divider_drag();
        self.state.focused_divider = self
            .state
            .focused_divider
            .filter(|_| layout.panes.len() == 3)
            .map(|divider| match (layout.stacked, divider) {
                (true, Divider::Column) => Divider::UpperRow,
                (true, Divider::RightRow) => Divider::LowerRow,
                (false, Divider::UpperRow) => Divider::Column,
                (false, Divider::LowerRow) => Divider::RightRow,
                _ => divider,
            });
    }

    pub(crate) fn focus_divider(&mut self, divider: Option<Divider>) {
        self.state.focused_divider = divider;
        self.state.agent_board.focused = None;
        self.state.recap.keyboard_row = None;
        self.request_redraw();
    }

    pub(crate) fn resize_divider(&mut self, divider: Divider, change: DividerChange) {
        self.focus_divider(Some(divider));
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
        let cycle = matches!(key, Key::Named(F6))
            && self.modifiers.difference(ModifiersState::SHIFT).is_empty();
        let current = self.state.focused_divider;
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
            self.state.focused_divider = None;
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
        let coordinate = if drag.divider == Divider::Column {
            x
        } else {
            y
        };
        if drag.extent > 0. {
            self.pointer.splits.move_divider(
                drag.divider,
                (coordinate + drag.offset - drag.origin) / drag.extent,
            );
            self.schedule_resize_flush();
            self.request_redraw();
        }
        true
    }
}
