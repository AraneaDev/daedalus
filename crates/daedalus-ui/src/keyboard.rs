use super::DaedalusApp;
use crate::viewport::ViewportMetrics;
use daedalus_ui::bridge::UiCommand;
use daedalus_ui::input::{
    UiAction, filter_modal_text, translate_overlay_key_with_modes, windows_terminal_shortcut,
};
use daedalus_ui::layout::HitTarget;
use daedalus_ui::state::{ActiveOverlay, SearchControl};
use winit::event::Ime;
use winit::keyboard::{Key, ModifiersState};

// A cleared preedit can mean cancellation or the prelude to a commit.
// Only a new composition, commit or IME reset ends that ambiguity.
#[derive(Default)]
pub(super) struct Composition {
    cleared: bool,
    invalidated: bool,
}

impl DaedalusApp {
    pub(super) fn invalidate_input(&mut self) {
        self.chord = Default::default();
        self.key_repeats = Default::default();
        if let Some(composition) = &mut self.composition {
            composition.invalidated = true;
        }
    }

    pub(super) fn handle_ime(&mut self, event: Ime) {
        self.chord = Default::default();
        match event {
            Ime::Preedit(text, _) if text.is_empty() => {
                if let Some(composition) = &mut self.composition {
                    composition.cleared = true;
                }
            }
            Ime::Preedit(..) => {
                if self.composition.as_ref().is_none_or(|c| c.cleared) {
                    self.composition = Some(Composition::default());
                }
            }
            Ime::Commit(text) => {
                if !self.composition.take().is_some_and(|c| c.invalidated) {
                    self.commit_text(text);
                }
            }
            Ime::Enabled | Ime::Disabled => self.composition = None,
        }
    }

    pub(super) fn key_pressed(
        &mut self,
        physical_key: winit::keyboard::PhysicalKey,
        logical_key: &winit::keyboard::Key,
        text: Option<&str>,
        repeat: bool,
    ) {
        if !self.key_repeats.accept_press(physical_key, repeat) {
            return;
        }
        if logical_key == &Key::Named(winit::keyboard::NamedKey::Escape)
            && self.pointer.cancel_order_drag()
        {
            self.key_repeats.suppress(physical_key);
            return;
        }
        let overlay = self.state.active_overlay();
        if overlay.is_some() {
            self.chord = Default::default();
        }
        if overlay.is_none() && self.copy_mode_key(logical_key, repeat) {
            self.key_repeats.suppress(physical_key);
            self.request_redraw();
            return;
        }
        if overlay.is_none()
            && self.state.image_preview_selected()
            && logical_key == &winit::keyboard::Key::Named(winit::keyboard::NamedKey::Escape)
        {
            self.key_repeats.suppress(physical_key);
            self.activate_session(HitTarget::CloseImageTab);
            return;
        }
        if overlay.is_none() {
            self.retire_unpainted_recap_focus();
            if self.state.focused_output_opener.is_some()
                && self.handle_output_opener_key(
                    self.viewport_metrics(),
                    physical_key,
                    logical_key,
                    repeat,
                )
            {
                return;
            }
        }
        if overlay.is_none() && self.handle_divider_key(physical_key, logical_key, repeat) {
            return;
        }
        if matches!(overlay, None | Some(ActiveOverlay::ActionPalette))
            && daedalus_ui::input::is_command_palette_shortcut(
                logical_key,
                self.modifiers,
                cfg!(target_os = "macos"),
            )
        {
            let action =
                self.key_repeats
                    .press(physical_key, repeat, UiAction::ToggleCommandPalette);
            self.handle_ui_action(action);
            return;
        }
        if overlay == Some(ActiveOverlay::FailureRecipients)
            && self.state.failure_recipients().is_some()
        {
            self.key_repeats.suppress(physical_key);
            use winit::keyboard::{Key, NamedKey};
            match logical_key {
                Key::Named(NamedKey::ArrowUp) => self.state.advance_failure_recipient(-1),
                Key::Named(NamedKey::ArrowDown) => self.state.advance_failure_recipient(1),
                Key::Named(NamedKey::Escape) => {
                    self.handle_ui_action(UiAction::FailureRecipientCancel)
                }
                Key::Named(NamedKey::Enter) if !repeat => {
                    self.handle_ui_action(UiAction::FailureRecipientConfirm);
                }
                _ => {}
            }
            self.request_redraw();
            return;
        }
        if matches!(
            overlay,
            Some(
                ActiveOverlay::SetupReview | ActiveOverlay::WorkspaceForm | ActiveOverlay::Settings
            )
        ) {
            if overlay == Some(ActiveOverlay::Settings)
                && self.modifiers.is_empty()
                && let Some(viewport) = self.viewport_metrics()
                && self.state.settings.scroll_output_key(
                    logical_key,
                    viewport.size.width as f32,
                    viewport.size.height as f32,
                    viewport.scale_factor,
                )
            {
                self.key_repeats.suppress(physical_key);
                self.request_redraw();
                return;
            }
            if self
                .key_repeats
                .form_press(physical_key, logical_key, repeat)
            {
                if overlay == Some(ActiveOverlay::SetupReview) {
                    self.setup_key(logical_key);
                } else if overlay == Some(ActiveOverlay::WorkspaceForm) {
                    self.workspace_form_key(logical_key);
                } else {
                    self.settings_key(logical_key);
                }
            }
            return;
        }
        if overlay.is_none()
            && (self.agent_board_key(logical_key, text, repeat)
                || self.handle_recap_key(logical_key, repeat))
        {
            self.key_repeats.suppress(physical_key);
            return;
        }
        if overlay.is_none() && self.handle_order_key(logical_key, repeat) {
            self.key_repeats.suppress(physical_key);
            return;
        }
        if overlay.is_none()
            && !repeat
            && self.composition.is_none()
            && let Some(binding) = self.chord.press(
                &self.ui_config.personalization,
                logical_key,
                self.modifiers,
                cfg!(target_os = "macos"),
                std::time::Instant::now(),
            )
        {
            self.key_repeats.suppress(physical_key);
            self.run_binding(binding);
            return;
        }
        let terminal_shortcut = if cfg!(target_os = "windows") && overlay.is_none() {
            windows_terminal_shortcut(logical_key, self.modifiers)
        } else {
            None
        };
        let activate_find_control = overlay == Some(ActiveOverlay::Search)
            && self
                .state
                .search
                .as_ref()
                .is_some_and(|search| search.focused_control() != SearchControl::Query)
            && self.modifiers.difference(ModifiersState::SHIFT).is_empty()
            && (matches!(
                logical_key,
                winit::keyboard::Key::Named(
                    winit::keyboard::NamedKey::Enter | winit::keyboard::NamedKey::Space
                )
            ) || matches!(logical_key, winit::keyboard::Key::Character(text) if text == " "));
        let shortcut = if activate_find_control {
            Some(UiAction::SearchActivateControl)
        } else {
            overlay
                .is_none()
                .then(|| {
                    self.ui_config.personalization.shortcut(
                        logical_key,
                        self.modifiers,
                        cfg!(target_os = "macos"),
                    )
                })
                .flatten()
                .or(terminal_shortcut)
        };
        let action = shortcut.unwrap_or_else(|| {
            let modes = self
                .state
                .focused_pane_id()
                .and_then(|id| self.state.panes.get(&id))
                .map_or_else(Default::default, |pane| pane.terminal_modes);
            translate_overlay_key_with_modes(
                logical_key,
                text,
                self.modifiers,
                overlay,
                cfg!(target_os = "macos"),
                modes,
            )
        });
        let action = self.key_repeats.press(physical_key, repeat, action);
        self.handle_ui_action(action);
    }

    fn run_binding(&mut self, binding: daedalus_ui::personalization::Binding) {
        use daedalus_ui::personalization::Binding;
        match binding {
            Binding::Consumed => {}
            Binding::Command(command) => {
                if self.state.global_palette_commands().contains(&command) {
                    self.handle_ui_action(command.ui_action());
                } else {
                    self.show_toast("Command unavailable here", false);
                }
            }
            Binding::Workspace(index) => {
                if let Some(id) = self
                    .state
                    .workspaces_in_sidebar_order()
                    .get(index)
                    .map(|w| w.id)
                {
                    self.activate_workspace(id);
                } else {
                    self.show_toast("Workspace unavailable", false);
                }
            }
            Binding::Terminal(index) => {
                if let Some((id, _)) = self
                    .state
                    .active_workspace()
                    .and_then(|w| self.state.visible_terminal_tabs(w).into_iter().nth(index))
                {
                    self.activate_session(HitTarget::SelectSession(id));
                } else {
                    self.show_toast("Terminal unavailable", false);
                }
            }
        }
    }

    fn copy_mode_key(&mut self, key: &Key, repeat: bool) -> bool {
        use daedalus_ui::selection::{Selection, copy_position, move_copy_edge};
        use winit::keyboard::NamedKey;
        if self.state.image_preview_selected()
            || self.state.agent_board.focused.is_some()
            || self.state.recap.keyboard_row.is_some()
            || self.state.focused_divider().is_some()
        {
            return false;
        }
        let Some(pane) = self
            .state
            .focused_pane_id()
            .and_then(|id| self.state.panes.get_mut(&id))
        else {
            return false;
        };
        let shortcut = (self.modifiers.control_key() || self.modifiers.super_key())
            && !self.modifiers.alt_key();
        let space = matches!(key, Key::Named(NamedKey::Space))
            || matches!(key, Key::Character(c) if c==" ");
        if !pane.in_copy_mode() {
            if !shortcut || !space || !self.modifiers.shift_key() {
                return false;
            }
            if !repeat && !pane.displayed_rows().is_empty() {
                pane.begin_copy_mode();
                self.invalidate_input();
                self.show_toast("Copy mode · Arrows move · Space anchors · Tab swaps ends · Enter copies · Esc exits", false);
            }
            return true;
        }
        let letter = |letter: &str| {
            shortcut && matches!(key, Key::Character(c) if c.eq_ignore_ascii_case(letter))
        };
        if key == &Key::Named(NamedKey::Escape) {
            pane.leave_copy_mode();
            self.invalidate_input();
            self.show_toast("Left copy mode", false);
        } else if key == &Key::Named(NamedKey::Enter) || letter("c") {
            if !repeat {
                self.copy_focused_selection();
            }
        } else if key == &Key::Named(NamedKey::PageUp) {
            self.handle_terminal_action(UiAction::ScrollPageUp);
        } else if key == &Key::Named(NamedKey::PageDown) {
            self.handle_terminal_action(UiAction::ScrollPageDown);
        } else if let Some(mut selection) = pane.selection {
            let rows = pane.displayed_rows();
            if letter("a") {
                if let Some(first) = copy_position(rows, 0, 0)
                    && let Some(last) = copy_position(rows, rows.len() - 1, u16::MAX)
                {
                    selection = Selection::new(first, last);
                }
            } else if space {
                selection.anchor = selection.head;
            } else if key == &Key::Named(NamedKey::Tab) && !repeat {
                std::mem::swap(&mut selection.anchor, &mut selection.head);
            } else if let Key::Named(key) = key {
                selection.head = move_copy_edge(rows, selection.head, *key);
            }
            pane.selection = Some(selection);
        }
        true
    }

    pub(super) fn commit_text(&mut self, text: String) {
        if self.state.active_overlay().is_none() {
            self.retire_unpainted_recap_focus();
            if self.state.focused_output_opener.take().is_some() {
                self.request_redraw();
            }
        }
        if self.state.active_overlay().is_none() && self.agent_board_text(&text) {
            return;
        }
        match self.state.active_overlay() {
            Some(ActiveOverlay::SetupReview) => {
                self.state.setup_review.insert_text(&text);
                self.request_redraw();
            }
            Some(ActiveOverlay::WorkspaceForm) => {
                self.state.workspace_form.insert_text(&text);
                self.request_redraw();
            }
            Some(ActiveOverlay::Settings) => {
                self.state.settings.insert_text(&text);
                self.request_redraw();
            }
            Some(ActiveOverlay::Worktree) => {
                if let Some(cleaned) = filter_modal_text(&text, false) {
                    self.handle_ui_action(UiAction::WorktreeModalText(cleaned));
                }
            }
            Some(ActiveOverlay::Search) => {
                if let Some(cleaned) = filter_modal_text(&text, true) {
                    self.handle_ui_action(UiAction::SearchText(cleaned));
                }
            }
            Some(ActiveOverlay::ActionPalette) => {
                if let Some(cleaned) = filter_modal_text(&text, true) {
                    self.handle_ui_action(UiAction::CommandPaletteText(cleaned));
                }
            }
            Some(
                ActiveOverlay::FailureRecipients
                | ActiveOverlay::AgentPicker
                | ActiveOverlay::CloseWorkspace
                | ActiveOverlay::CloseTerminal
                | ActiveOverlay::StopWorkspace
                | ActiveOverlay::LocalAction,
            ) => {}
            None if self.state.recap.keyboard_row.is_none()
                && self.state.agent_board.focused.is_none()
                && self.state.focused_divider().is_none()
                && !text.is_empty()
                && !text.chars().all(char::is_control) =>
            {
                if text.chars().any(char::is_control) {
                    self.handle_terminal_action(UiAction::SendBytes(text.into_bytes()));
                } else {
                    self.send_focused_terminal_input(|pane_id| UiCommand::SendTerminalText {
                        pane_id,
                        text,
                    });
                }
            }
            None => {}
        }
    }

    pub(super) fn handle_output_opener_key(
        &mut self,
        metrics: Option<ViewportMetrics>,
        physical_key: winit::keyboard::PhysicalKey,
        key: &winit::keyboard::Key,
        repeat: bool,
    ) -> bool {
        use winit::keyboard::{Key, NamedKey};
        if self.state.focused_output_opener.is_none() {
            return false;
        }
        let target = metrics.and_then(|metrics| {
            self.state
                .output_focus_target(&self.layout_for(metrics))
                .map(|(target, _)| target)
        });
        if let Some(target) = target
            && self.modifiers.is_empty()
        {
            let activate = matches!(key, Key::Named(NamedKey::Enter | NamedKey::Space))
                || matches!(key, Key::Character(text) if text == " ");
            if activate || matches!(key, Key::Named(NamedKey::Escape)) {
                self.key_repeats.suppress(physical_key);
                if !repeat {
                    self.state.focused_output_opener = None;
                    if activate {
                        match target {
                            HitTarget::SidebarFailedRun(workspace) => {
                                self.open_sidebar_failure(workspace)
                            }
                            _ => self.activate_session(target),
                        }
                    }
                    self.request_redraw();
                }
                return true;
            }
        }
        self.state.focused_output_opener = None;
        self.request_redraw();
        false
    }

    pub(super) fn form_paste_key(&self, key: &Key) -> bool {
        (self.modifiers.control_key() || self.modifiers.super_key())
            && matches!(key,Key::Character(c) if c.eq_ignore_ascii_case("v"))
    }

    pub(super) fn form_clipboard(&mut self) -> Option<String> {
        match self.read_clipboard_text() {
            Ok(text) => Some(text),
            Err(err) => {
                match self.state.active_overlay() {
                    Some(ActiveOverlay::Settings) => self.state.settings.show_error(err),
                    Some(ActiveOverlay::WorkspaceForm) => {
                        self.state.workspace_form.error = Some(err)
                    }
                    Some(ActiveOverlay::SetupReview) => self.state.setup_review.feedback = err,
                    _ => self.show_toast(err, true),
                }
                None
            }
        }
    }
}
