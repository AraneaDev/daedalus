use super::DaedalusApp;
use super::wheel::ScrollTarget;
use daedalus_proto::{MouseTracking, PaneId, PaneRole, PaneStatus, TerminalModes};
use daedalus_ui::bridge::UiCommand;
use daedalus_ui::{layout::HitTarget, state::PaneViewState};
use std::time::Instant;
use winit::{event::MouseScrollDelta, keyboard::ModifiersState};

const MAX_WHEEL_REPORTS_PER_EVENT: usize = 64;

#[derive(Clone, Copy)]
pub(super) struct TerminalPress {
    pane_id: PaneId,
    modes: TerminalModes,
    cell: (u16, u16),
    button: TerminalButton,
    modifiers: ModifiersState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TerminalButton {
    Left = 0,
    Right = 2,
}

#[derive(Clone, Copy)]
enum TerminalMouseEvent {
    Press(TerminalButton),
    Release(TerminalButton),
    Motion(Option<TerminalButton>),
    Wheel { up: bool },
}

fn terminal_mouse_report(
    modes: TerminalModes,
    event: TerminalMouseEvent,
    modifiers: ModifiersState,
    (col, row): (u16, u16),
) -> Option<Vec<u8>> {
    use TerminalMouseEvent::{Motion, Press, Release, Wheel};
    let button = match (modes.mouse, event) {
        (MouseTracking::Off, _) => return None,
        (_, Press(button)) => button as u8,
        (_, Wheel { up }) => {
            if up {
                64
            } else {
                65
            }
        }
        (MouseTracking::Press, Release(_)) => return None,
        (_, Release(button)) if modes.sgr_mouse => button as u8,
        (_, Release(_)) => 3,
        (MouseTracking::Drag | MouseTracking::Any, Motion(Some(button))) => 32 + button as u8,
        (MouseTracking::Any, Motion(None)) => 35,
        (_, Motion(_)) => return None,
    };
    let modifiers = if modes.mouse == MouseTracking::Press {
        0
    } else {
        (u8::from(modifiers.shift_key()) * 4)
            | (u8::from(modifiers.alt_key()) * 8)
            | (u8::from(modifiers.control_key()) * 16)
    };
    let code = button | modifiers;
    let x = u32::from(col) + 1;
    let y = u32::from(row) + 1;
    if modes.sgr_mouse {
        let end = if matches!(event, Release(_)) {
            'm'
        } else {
            'M'
        };
        Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes())
    } else {
        Some(vec![
            b'\x1b',
            b'[',
            b'M',
            code + 32,
            u8::try_from(x + 32).ok()?,
            u8::try_from(y + 32).ok()?,
        ])
    }
}

fn live_terminal_modes(pane: &PaneViewState) -> Option<TerminalModes> {
    (!pane.in_copy_mode()
        && pane.follows_live()
        && pane.requested_scroll_offset == 0
        && !matches!(pane.summary.status, PaneStatus::Exited { .. }))
    .then_some(pane.terminal_modes)
}

fn is_link_click_modifier_for_platform(mods: ModifiersState, is_macos: bool) -> bool {
    if is_macos {
        mods.super_key() && !mods.control_key() && !mods.alt_key()
    } else {
        mods.control_key() && !mods.super_key() && !mods.alt_key()
    }
}

fn is_link_click_modifier(mods: ModifiersState) -> bool {
    is_link_click_modifier_for_platform(mods, cfg!(target_os = "macos"))
}

impl DaedalusApp {
    pub(crate) fn right_click_at(&mut self, metrics: crate::ViewportMetrics) {
        if self.pointer.awaiting_paint || self.pointer.terminal_press.is_some() {
            return;
        }
        let hit = self.pointer_hit(&self.layout_for(metrics), metrics);
        let HitTarget::PaneViewport { role, col, row } = hit.target else {
            return;
        };
        if !hit.viewport_available {
            return;
        }
        self.state.focus_clicked_pane(role);
        let Some(pane) = self.state.pane_at(role) else {
            return;
        };
        let pane_id = pane.summary.id;
        let cell = (col, row);
        if !self.modifiers.shift_key()
            && self.state.terminal_input_notice().is_none()
            && col < pane.summary.cols
            && row < pane.summary.rows
            && let Some(modes) = live_terminal_modes(pane)
            && modes.mouse != MouseTracking::Off
            && self.preferences.right_click_program(pane_id)
            && let Some(data) = terminal_mouse_report(
                modes,
                TerminalMouseEvent::Press(TerminalButton::Right),
                self.modifiers,
                cell,
            )
        {
            if self.send_command(UiCommand::SendInput { pane_id, data }) {
                self.pointer.terminal_press = Some(TerminalPress {
                    pane_id,
                    modes,
                    cell,
                    button: TerminalButton::Right,
                    modifiers: self.modifiers,
                });
            }
            self.request_redraw();
        } else {
            self.activate_terminal_tool(daedalus_ui::layout::TerminalTool::Actions);
        }
    }

    pub(crate) fn handle_right_mouse_up(&mut self) {
        self.release_terminal_mouse(TerminalButton::Right);
    }

    pub(super) fn handle_terminal_press(
        &mut self,
        role: PaneRole,
        col: u16,
        row: u16,
        rendered_rows: u16,
    ) {
        self.state.focus_clicked_pane(role);
        self.pointer.size_claim_on_release = None;
        if is_link_click_modifier(self.modifiers) {
            self.claim_focused_terminal_size();
            self.open_clicked_link(role, col, row);
            self.request_redraw();
            return;
        }
        if let Some(pane_id) = self.state.pane_id_at(role)
            && let Some(pane) = self.state.panes.get_mut(&pane_id)
        {
            let cell = (col, row);
            if !self.modifiers.shift_key()
                && let Some(modes) = live_terminal_modes(pane)
                && let Some(data) = terminal_mouse_report(
                    modes,
                    TerminalMouseEvent::Press(TerminalButton::Left),
                    self.modifiers,
                    cell,
                )
            {
                self.pointer.last_click = None;
                self.pointer.terminal_hover = None;
                self.claim_focused_terminal_size();
                if self.send_command(UiCommand::SendInput { pane_id, data }) {
                    self.pointer.terminal_press = Some(TerminalPress {
                        pane_id,
                        modes,
                        cell,
                        button: TerminalButton::Left,
                        modifiers: self.modifiers,
                    });
                }
            } else {
                self.pointer
                    .select_at(pane, col, row, rendered_rows, Instant::now());
                self.pointer.size_claim_on_release = Some(pane_id);
            }
        }
        self.request_redraw();
    }

    pub(crate) fn report_terminal_wheel(
        &mut self,
        role: PaneRole,
        (col, row): (u16, u16),
        delta: MouseScrollDelta,
        cell_height: f32,
    ) -> bool {
        if self.modifiers.shift_key() || self.state.has_input_overlay() {
            return false;
        }
        let (x, y) = match delta {
            MouseScrollDelta::LineDelta(x, y) => (f64::from(x), f64::from(y)),
            MouseScrollDelta::PixelDelta(pos) => (pos.x, pos.y),
        };
        if y == 0. || x.abs() > y.abs() {
            return false;
        }
        let Some(pane) = self.state.pane_at(role) else {
            return false;
        };
        let Some(modes) = live_terminal_modes(pane) else {
            return false;
        };
        let Some(report) = terminal_mouse_report(
            modes,
            TerminalMouseEvent::Wheel { up: y > 0. },
            self.modifiers,
            (col, row),
        )
        .filter(|_| col < pane.summary.cols && row < pane.summary.rows) else {
            return false;
        };
        let pane_id = pane.summary.id;
        let steps =
            self.wheel_scroll
                .steps(ScrollTarget::TerminalMouse(pane_id), delta, cell_height);
        let count = steps.unsigned_abs().min(MAX_WHEEL_REPORTS_PER_EVENT);
        if count > 0 {
            self.send_command(UiCommand::SendInput {
                pane_id,
                data: report.repeat(count),
            });
        }
        true
    }

    pub(super) fn release_terminal_mouse(&mut self, button: TerminalButton) {
        if self
            .pointer
            .terminal_press
            .is_some_and(|press| press.button != button)
        {
            return;
        }
        self.finish_terminal_mouse(Some(self.modifiers));
    }

    /// A keyboard shortcut should not add its modifiers to the synthetic release.
    pub(crate) fn finish_terminal_mouse(&mut self, modifiers: Option<ModifiersState>) {
        if let Some(press) = self.pointer.terminal_press.take()
            && let Some(pane) = self.state.panes.get(&press.pane_id)
            && !matches!(pane.summary.status, PaneStatus::Exited { .. })
            && !pane.in_copy_mode()
            && pane.terminal_modes.mouse != MouseTracking::Off
            && pane.terminal_modes.sgr_mouse == press.modes.sgr_mouse
            && let Some(data) = terminal_mouse_report(
                press.modes,
                TerminalMouseEvent::Release(press.button),
                modifiers.unwrap_or(press.modifiers),
                press.cell,
            )
        {
            self.send_command(UiCommand::SendInput {
                pane_id: press.pane_id,
                data,
            });
        }
    }

    pub(super) fn report_terminal_motion(&mut self, target: Option<HitTarget>) {
        let Some(HitTarget::PaneViewport { role, col, row }) = target else {
            self.pointer.terminal_hover = None;
            return;
        };
        let Some(pane) = self.state.pane_at(role) else {
            return;
        };
        let pane_id = pane.summary.id;
        let Some(modes) = live_terminal_modes(pane) else {
            return;
        };
        let cell = (col, row);
        let pressed = if let Some(press) = &mut self.pointer.terminal_press {
            if press.pane_id != pane_id
                || press.cell == cell
                || (!press.modes.sgr_mouse && (col >= 223 || row >= 223))
            {
                return;
            }
            press.cell = cell;
            Some(press.button)
        } else {
            if self.pointer.terminal_hover == Some((pane_id, col, row))
                || modes.mouse != MouseTracking::Any
                || self.modifiers.shift_key()
            {
                return;
            }
            self.pointer.terminal_hover = Some((pane_id, col, row));
            None
        };
        if let Some(data) = terminal_mouse_report(
            modes,
            TerminalMouseEvent::Motion(pressed),
            self.modifiers,
            cell,
        ) {
            self.send_command(UiCommand::SendInput { pane_id, data });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_mouse_formats_legacy_clicks_and_sgr_motion() {
        use TerminalMouseEvent::{Motion, Press, Release};
        let mut modes = TerminalModes {
            mouse: MouseTracking::Button,
            ..TerminalModes::default()
        };
        let modifiers = ModifiersState::empty();
        let cell = (1, 2);
        assert_eq!(
            terminal_mouse_report(modes, Press(TerminalButton::Left), modifiers, cell).as_deref(),
            Some(&b"\x1b[M \"#"[..])
        );
        assert_eq!(
            terminal_mouse_report(modes, Release(TerminalButton::Left), modifiers, cell).as_deref(),
            Some(&b"\x1b[M#\"#"[..])
        );
        assert!(
            terminal_mouse_report(modes, Motion(Some(TerminalButton::Left)), modifiers, cell)
                .is_none()
        );
        assert!(
            terminal_mouse_report(modes, Press(TerminalButton::Left), modifiers, (223, 0))
                .is_none()
        );
        modes.mouse = MouseTracking::Drag;
        modes.sgr_mouse = true;
        assert_eq!(
            terminal_mouse_report(modes, Motion(Some(TerminalButton::Left)), modifiers, cell)
                .as_deref(),
            Some(&b"\x1b[<32;2;3M"[..])
        );
        assert!(terminal_mouse_report(modes, Motion(None), modifiers, cell).is_none());
    }

    #[test]
    fn link_click_modifier_matches_platform_convention() {
        let ctrl = ModifiersState::CONTROL;
        let cmd = ModifiersState::SUPER;

        // Linux uses Ctrl+Click
        assert!(is_link_click_modifier_for_platform(ctrl, false));
        assert!(!is_link_click_modifier_for_platform(cmd, false));
        assert!(!is_link_click_modifier_for_platform(
            ctrl | ModifiersState::ALT,
            false
        ));

        // macOS uses Cmd+Click
        assert!(is_link_click_modifier_for_platform(cmd, true));
        assert!(!is_link_click_modifier_for_platform(ctrl, true));
        assert!(!is_link_click_modifier_for_platform(
            cmd | ModifiersState::ALT,
            true
        ));

        let expected_current = if cfg!(target_os = "macos") {
            is_link_click_modifier(cmd) && !is_link_click_modifier(ctrl)
        } else {
            is_link_click_modifier(ctrl) && !is_link_click_modifier(cmd)
        };
        assert!(expected_current);
    }
}
