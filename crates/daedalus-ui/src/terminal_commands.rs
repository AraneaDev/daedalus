use super::DaedalusApp;
use daedalus_proto::{PaneId, PaneRole, PaneStatus};
use daedalus_ui::{
    bridge::UiCommand,
    input::{TerminalCloseAction, UiAction},
    links::{browser_link_at, detect_link_in_row},
    selection::extract_selected_text,
};
use tracing::warn;

impl DaedalusApp {
    pub(super) fn ensure_clipboard(&mut self) -> Result<&mut arboard::Clipboard, String> {
        if self.clipboard.is_none() {
            let cb =
                arboard::Clipboard::new().map_err(|err| format!("Clipboard unavailable: {err}"))?;
            self.clipboard = Some(cb);
        }
        Ok(self.clipboard.as_mut().expect("clipboard initialized"))
    }

    pub(super) fn read_clipboard_text(&mut self) -> Result<String, String> {
        self.ensure_clipboard()?
            .get_text()
            .map_err(|error| format!("Failed to read clipboard: {error}"))
    }

    pub(super) fn write_clipboard_text(&mut self, text: String) -> Result<(), String> {
        self.ensure_clipboard()?
            .set_text(text)
            .map_err(|error| format!("Failed to copy to clipboard: {error}"))
    }

    pub(super) fn preview_image(&mut self) {
        let Some(pane_id) = self.state.focused_pane_id() else {
            return;
        };
        if self
            .state
            .image_preview
            .as_ref()
            .is_some_and(|(id, _)| *id == pane_id)
        {
            self.state.image_preview = None;
            self.state.pending_image_preview = None;
            self.request_redraw();
            return;
        }
        let Some(pane) = self.state.panes.get(&pane_id) else {
            return;
        };
        let Some(path) = self.state.selected_png_path() else {
            self.show_toast(
                "Select a workspace PNG path in the terminal to preview it",
                false,
            );
            return;
        };
        let token = uuid::Uuid::new_v4();
        if self.send_command(UiCommand::PreviewImage {
            workspace_id: pane.summary.workspace_id,
            pane_id,
            token,
            path,
        }) {
            self.state.pending_image_preview = Some((pane_id, token));
        }
    }

    pub(super) fn copy_focused_selection(&mut self) {
        let Some(pane_id) = self.state.focused_pane_id() else {
            return;
        };
        let selected_text = self.state.panes.get(&pane_id).and_then(|pane| {
            let sel = pane.selection?;
            let text = extract_selected_text(pane.displayed_rows(), &sel);
            (!text.is_empty()).then_some(text)
        });
        let Some(text) = selected_text else {
            return;
        };

        match self.write_clipboard_text(text) {
            Ok(()) => self.show_toast("Copied selection to clipboard", false),
            Err(err) => self.show_toast(err, true),
        }
    }

    pub(super) fn clipboard_text(&mut self) -> Option<String> {
        match self.read_clipboard_text() {
            Ok(text) => (!text.is_empty()).then_some(text),
            Err(err) => {
                self.show_toast(err, true);
                None
            }
        }
    }

    pub(super) fn paste_clipboard_to_focused(&mut self) {
        if self.focused_input_pane_id().is_some()
            && let Some(text) = self.clipboard_text()
        {
            self.send_focused_terminal_input(|pane_id| UiCommand::Paste {
                pane_id,
                data: text.into_bytes(),
            });
        }
    }

    pub(super) fn clicked_link(
        &self,
        role: PaneRole,
        col: u16,
        row: u16,
    ) -> Option<daedalus_ui::links::DetectedLink> {
        let pane = self.state.pane_for_role(role)?;
        let rows = pane.visible_rows();
        browser_link_at(rows, row as usize, col as usize).or_else(|| {
            if self.state.remote_host.is_some() {
                return None;
            }
            let cwd = pane.summary.cwd.as_deref();
            let root = self
                .state
                .active_workspace()
                .map(|ws| ws.root_dir.as_path());
            detect_link_in_row(rows.get(row as usize)?, col as usize, cwd, root)
                .filter(|link| matches!(link, daedalus_ui::links::DetectedLink::File { .. }))
        })
    }

    pub(super) fn reviewed_clicked_link(
        &mut self,
        role: PaneRole,
        col: u16,
        row: u16,
    ) -> Option<daedalus_ui::links::DetectedLink> {
        let link = self.clicked_link(role, col, row);
        let advertised = self.pointer.hovered_url.as_deref();
        let current = match &link {
            Some(daedalus_ui::links::DetectedLink::Url(url)) => Some(url.as_str()),
            _ => None,
        };
        if advertised.is_some() && advertised != current {
            self.update_link_hover(current.map(str::to_owned));
            return None;
        }
        link
    }

    pub(super) fn open_clicked_link(&mut self, role: PaneRole, col: u16, row: u16) {
        let Some(link) = self.reviewed_clicked_link(role, col, row) else {
            return;
        };

        if let Err(err) = self.open_local_link(&link) {
            warn!(error = %err, link = ?link, "failed to open clicked link");
            self.show_toast(format!("Failed to open link: {err}"), true);
        }
    }

    pub(super) fn request_scrollback_if_needed(&mut self, pane_id: PaneId) {
        self.retire_stale_find_anchor();
        let Some(pane) = self.state.panes.get_mut(&pane_id) else {
            return;
        };
        if let Some(generation) = pane.begin_scrollback_request() {
            let command = UiCommand::RequestScrollback {
                pane_id,
                generation,
                offset_from_bottom: pane.requested_scroll_offset,
                count: pane.history_page_rows(),
                live_rows: usize::from(pane.summary.rows).max(1),
            };
            if !self.send_command(command)
                && let Some(pane) = self.state.panes.get_mut(&pane_id)
            {
                pane.fail_scrollback(generation);
            }
        }
    }

    pub(super) fn configure_history_page(&mut self, pane_id: PaneId) {
        let Some(pane) = self.state.panes.get(&pane_id) else {
            return;
        };
        let role = pane.summary.role;
        if self.state.pane_id_for_role(role) == Some(pane_id)
            && let Some(rows) = self
                .compute_current_layout()
                .and_then(|layout| layout.pane(role).map(|pane| pane.rows))
            && let Some(pane) = self.state.panes.get_mut(&pane_id)
        {
            pane.set_rendered_rows(rows);
        }
    }

    pub(super) fn scroll_pane(
        &mut self,
        pane_id: PaneId,
        delta: isize,
        rendered_rows: Option<u16>,
    ) {
        if delta == 0 {
            return;
        }
        self.cancel_find_anchor_for(pane_id);
        let Some(pane) = self.state.panes.get_mut(&pane_id) else {
            return;
        };
        if let Some(rows) = rendered_rows {
            pane.set_rendered_rows(rows);
        }
        let delta = pane.scroll_shifted_live(delta);
        if delta > 0 {
            // Older daemons omit history length from deltas. Let the daemon clamp the request.
            let offset = pane
                .requested_scroll_offset
                .max(pane.history_live_origin())
                .saturating_add(delta as usize);
            pane.set_scroll_offset(offset);
        } else if delta < 0 {
            pane.adjust_scroll_offset(delta);
        }
        self.request_scrollback_if_needed(pane_id);
        self.request_redraw();
    }

    fn focused_input_pane_id(&self) -> Option<PaneId> {
        self.state.focused_pane_id().filter(|id| {
            self.state
                .panes
                .get(id)
                .is_some_and(|pane| !matches!(pane.summary.status, PaneStatus::Exited { .. }))
        })
    }

    pub(super) fn send_focused_terminal_input(
        &mut self,
        command: impl FnOnce(PaneId) -> UiCommand,
    ) {
        let Some(pane_id) = self.focused_input_pane_id() else {
            return;
        };
        if self.send_command(command(pane_id)) {
            self.cancel_find_anchor_for(pane_id);
            if let Some(pane) = self.state.panes.get_mut(&pane_id) {
                pane.reset_scroll();
                pane.selection = None;
            }
            self.request_redraw();
        }
    }

    pub(super) fn open_terminal_close(&mut self, pane: PaneId) {
        if self.state.active_overlay().is_none() && self.state.can_close_terminal(pane) {
            self.pointer.end_drag();
            self.state.terminal_close_modal.open(pane);
            self.request_redraw();
        }
    }

    fn terminal_close_action(&mut self, action: TerminalCloseAction) {
        if self.state.active_overlay() != Some(daedalus_ui::state::ActiveOverlay::CloseTerminal) {
            return;
        }
        let target = self
            .state
            .terminal_close_modal
            .target
            .expect("visible terminal close");
        let can_confirm = self.state.can_close_terminal(target);
        let modal = &mut self.state.terminal_close_modal;
        let action = match action {
            TerminalCloseAction::Activate if modal.confirm_focused && can_confirm => {
                TerminalCloseAction::Confirm
            }
            TerminalCloseAction::Activate => TerminalCloseAction::Cancel,
            action => action,
        };
        match action {
            TerminalCloseAction::CycleFocus => {
                modal.confirm_focused = can_confirm && !modal.confirm_focused
            }
            TerminalCloseAction::Focus(confirm) => modal.confirm_focused = can_confirm && confirm,
            TerminalCloseAction::Cancel => modal.close(),
            TerminalCloseAction::Confirm if can_confirm => {
                modal.close();
                if !self.send_command(UiCommand::ClosePane(target)) {
                    self.show_toast("Reconnect to close this terminal.", true);
                }
            }
            _ => {}
        }
        self.request_redraw();
    }

    pub(super) fn handle_terminal_action(&mut self, action: UiAction) {
        match action {
            UiAction::CloseTerminal => {
                if let Some(id) = self.state.focused_pane_id() {
                    self.open_terminal_close(id);
                }
            }
            UiAction::TerminalClose(action) => self.terminal_close_action(action),
            UiAction::ScrollPageUp | UiAction::ScrollPageDown => {
                let Some(pane_id) = self.state.focused_pane_id() else {
                    return;
                };
                self.configure_history_page(pane_id);
                let Some(pane) = self.state.panes.get(&pane_id) else {
                    return;
                };
                let page = (pane.history_page_rows() as isize - 1).max(1);
                let delta = if action == UiAction::ScrollPageUp {
                    page
                } else {
                    -page
                };
                self.scroll_pane(pane_id, delta, None);
            }
            UiAction::ScrollToBottom => {
                if let Some(pane_id) = self.state.focused_pane_id() {
                    self.cancel_find_anchor_for(pane_id);
                    if let Some(pane) = self.state.panes.get_mut(&pane_id) {
                        pane.reset_scroll();
                    }
                }
                self.request_redraw();
            }
            UiAction::SendBytes(data) => {
                self.send_focused_terminal_input(|pane_id| UiCommand::SendInput { pane_id, data });
            }
            _ => unreachable!("action routed to the wrong handler"),
        }
    }
}
