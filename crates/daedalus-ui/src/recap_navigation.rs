use super::DaedalusApp;
use daedalus_ui::recap::RecapEntry;

impl DaedalusApp {
    pub(super) fn focus_recap(&mut self, row: Option<RecapEntry>) {
        let mut changed = self.state.recap.keyboard_row != row;
        if row.is_some() {
            changed |= self.state.focused_divider.take().is_some();
            changed |= self.state.agent_board.focused.take().is_some();
        }
        self.state.recap.keyboard_row = row;
        if changed {
            self.request_redraw();
        }
    }

    pub(super) fn activate_recap(&mut self, row: RecapEntry) -> bool {
        if self.state.recap_row_target(&row).is_none() {
            return false;
        }
        self.focus_recap(Some(row.clone()));
        if self.state.focus_recap_row(&row) {
            self.schedule_resize_flush();
            self.request_redraw();
        }
        true
    }

    pub(super) fn retire_unpainted_recap_focus(&mut self) {
        if let Some(row) = self.state.recap.keyboard_row.as_ref()
            && (self.state.recap_row_target(row).is_none()
                || !self.renderer.as_ref().is_some_and(|renderer| {
                    renderer
                        .recap_targets(self.state.active_workspace_id)
                        .iter()
                        .any(|(_, painted)| painted == row)
                }))
        {
            self.focus_recap(None);
        }
    }

    pub(super) fn handle_recap_accessibility(
        &mut self,
        request: &accesskit::ActionRequest,
    ) -> bool {
        let Some(row) = self.terminal_controls.recap_action(&self.state, request) else {
            return false;
        };
        if request.action == accesskit::Action::Focus {
            self.focus_recap(Some(row));
        } else {
            self.activate_recap(row);
        }
        true
    }

    pub(super) fn handle_recap_key(&mut self, key: &winit::keyboard::Key, repeat: bool) -> bool {
        use winit::keyboard::{Key, NamedKey};
        let open = daedalus_ui::input::is_primary_shift_char(
            key,
            self.modifiers,
            "y",
            cfg!(target_os = "macos"),
        );
        if !open && self.state.recap.keyboard_row.is_none() {
            return false;
        }
        let targets: Vec<&RecapEntry> = self
            .renderer
            .as_ref()
            .into_iter()
            .flat_map(|renderer| renderer.recap_targets(self.state.active_workspace_id))
            .map(|(_, row)| row)
            .filter(|row| self.state.recap_row_target(row).is_some())
            .collect();
        let selected = self
            .state
            .recap
            .keyboard_row
            .as_ref()
            .and_then(|current| targets.iter().position(|row| *row == current));
        if !repeat {
            let next = match key {
                _ if open => targets.first().map(|row| (*row).clone()),
                Key::Named(NamedKey::ArrowDown | NamedKey::ArrowUp) if !targets.is_empty() => {
                    let index = selected.unwrap_or(0);
                    let next = if matches!(key, Key::Named(NamedKey::ArrowUp)) {
                        index.checked_sub(1).unwrap_or(targets.len() - 1)
                    } else {
                        (index + 1) % targets.len()
                    };
                    Some(targets[next].clone())
                }
                Key::Named(NamedKey::Enter) => {
                    if let Some(index) = selected {
                        self.activate_recap(targets[index].clone());
                    }
                    None
                }
                Key::Named(NamedKey::Escape) => None,
                _ => self.state.recap.keyboard_row.clone(),
            };
            self.focus_recap(next);
        }
        true
    }
}
