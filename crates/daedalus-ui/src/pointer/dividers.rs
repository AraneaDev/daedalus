use daedalus_ui::layout::{Divider, DividerChange, WorkspaceLayout};
use winit::keyboard::{Key, ModifiersState, NamedKey, PhysicalKey};

use super::DaedalusApp;

#[derive(Clone, Copy)]
pub(super) struct DividerDrag {
    pub(super) divider: Divider,
    origin: f32,
    extent: f32,
    offset: f32,
}

pub(super) fn divider_at(
    layout: &WorkspaceLayout,
    x: f32,
    y: f32,
    scale: f32,
) -> Option<DividerDrag> {
    let handle = layout
        .dividers(scale)
        .into_iter()
        .find(|handle| handle.bounds.contains(x, y))?;
    let pointer = if handle.divider.is_column() { x } else { y };
    Some(DividerDrag {
        divider: handle.divider,
        origin: handle.origin,
        extent: handle.extent,
        offset: handle.center - pointer,
    })
}

impl DaedalusApp {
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
