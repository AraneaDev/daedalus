use super::DaedalusApp;
use daedalus_proto::{PaneId, PaneRole, PaneStatus};
use daedalus_ui::{
    bridge::UiCommand,
    input::{TerminalCloseAction, UiAction},
    layout::TerminalTool,
    links::{browser_link_at, detect_link_in_row, workspace_png_at},
    state::{ConnectionState, SessionAction, TerminalMenuAction},
};
use tracing::warn;

impl DaedalusApp {
    pub(super) fn activate_terminal_tool(&mut self, tool: TerminalTool) {
        if !self.state.terminal_tool_enabled(tool) {
            return;
        }
        let action = match tool {
            TerminalTool::Find => UiAction::ToggleSearch,
            TerminalTool::Older => UiAction::ScrollPageUp,
            TerminalTool::Live => UiAction::ScrollToBottom,
            TerminalTool::TakeSize => UiAction::TakeResizeOwnership,
            TerminalTool::Actions => {
                self.open_terminal_menu();
                return;
            }
        };
        self.handle_ui_action(action);
    }

    fn terminal_menu_actions(&self, id: PaneId) -> Vec<TerminalMenuAction> {
        use TerminalMenuAction::*;
        let Some(pane) = self.state.panes.get(&id) else {
            return Vec::new();
        };
        let connected = self.state.connection == ConnectionState::Connected;
        let running = connected
            && self.state.terminal_input_notice().is_none()
            && !matches!(pane.summary.status, PaneStatus::Exited { .. });
        let can_replace_agent = connected && pane.summary.role == PaneRole::Agent;
        [
            (
                Tool(TerminalTool::Find),
                self.state.terminal_tool_enabled(TerminalTool::Find),
            ),
            (
                Tool(TerminalTool::Older),
                self.state.terminal_tool_enabled(TerminalTool::Older),
            ),
            (
                Tool(TerminalTool::Live),
                self.state.terminal_tool_enabled(TerminalTool::Live),
            ),
            (
                Tool(TerminalTool::TakeSize),
                self.state.terminal_tool_enabled(TerminalTool::TakeSize),
            ),
            (Interrupt, running),
            (Copy, pane.selection.is_some()),
            (Paste, running),
            (
                PasteImage,
                running && self.state.daemon_features.image_session.is_some(),
            ),
            (AgentPresets, can_replace_agent),
            (ReplaceAgent, can_replace_agent),
            (
                InspectFailure,
                connected
                    && pane.summary.role == PaneRole::Runner
                    && pane.summary.has_failure_trace,
            ),
            (
                if self.preferences.right_click_program(id) {
                    RightClickMenu
                } else {
                    RightClickProgram
                },
                true,
            ),
            (Close, self.state.can_close_terminal(id)),
        ]
        .into_iter()
        .filter_map(|(action, enabled)| enabled.then_some(action))
        .collect()
    }

    fn open_terminal_menu(&mut self) {
        let Some(pane) = self.state.focused_pane_id() else {
            return;
        };
        let navigation = self.state.terminal_navigation();
        let actions = self
            .terminal_menu_actions(pane)
            .into_iter()
            .map(|action| SessionAction::Terminal {
                pane,
                navigation,
                action,
            })
            .collect::<Vec<_>>();
        if actions.is_empty() {
            self.show_toast("No terminal actions available.", false);
        } else {
            self.open_session_choices(actions);
        }
    }

    pub(super) fn confirm_terminal_menu_action(
        &mut self,
        pane: PaneId,
        navigation: u64,
        action: TerminalMenuAction,
    ) {
        if self.state.focused_pane_id() != Some(pane)
            || self.state.terminal_navigation() != navigation
            || !self.terminal_menu_actions(pane).contains(&action)
        {
            self.show_toast("The terminal changed. Reopen Terminal actions.", true);
            return;
        }
        use TerminalMenuAction::*;
        match action {
            Tool(tool) => self.activate_terminal_tool(tool),
            Interrupt => self.handle_ui_action(UiAction::SendBytes(vec![3])),
            Copy => self.copy_focused_selection(),
            Paste => self.paste_clipboard_to_focused(),
            PasteImage => self.pick_terminal_image(pane, navigation),
            AgentPresets => self.open_agent_picker(),
            ReplaceAgent => self.open_agent_replacement(pane, navigation),
            InspectFailure => {
                if let Some(workspace) = self.state.active_workspace_id
                    && !self.request_runner_failure_review(
                        workspace,
                        pane,
                        super::runner_failure::FailureReviewOrigin::Sessions,
                    )
                {
                    self.show_toast("Reconnect to inspect failed runs.", true);
                }
            }
            RightClickProgram | RightClickMenu => {
                let program = action == RightClickProgram;
                if let Err(error) = self.preferences.save_right_click_program(pane, program) {
                    self.show_toast(
                        format!("Could not save right-click preference: {error}"),
                        true,
                    );
                } else if program {
                    self.show_toast("Shift + right-click opens Terminal actions.", false);
                }
            }
            Close => self.open_terminal_close(pane),
        }
    }

    fn request_image_preview(&mut self, pane_id: PaneId, path: String) {
        let Some(pane) = self.state.panes.get(&pane_id) else {
            return;
        };
        let workspace_id = pane.summary.workspace_id;
        self.state.advance_terminal_navigation();
        let token = uuid::Uuid::new_v4();
        if self.send_command(UiCommand::PreviewImage {
            workspace_id,
            pane_id,
            token,
            path: path.clone(),
        }) {
            self.state.image_preview.pending = Some((pane_id, token, path));
        }
    }

    pub(super) fn copy_focused_selection(&mut self) {
        if self.state.image_preview_selected() {
            return;
        }
        let Some(pane_id) = self.state.focused_pane_id() else {
            return;
        };
        let navigation = self.state.terminal_navigation();
        let Some(pane) = self.state.panes.get_mut(&pane_id) else {
            return;
        };
        if pane.queue_copy_if_loading(navigation) {
            self.show_toast("Loading selection from history…", false);
            return;
        }
        let text = match pane.selected_text() {
            Ok(text) if !text.is_empty() => text,
            Err(message) => return self.show_toast(message, true),
            _ => return,
        };
        match self.write_clipboard_text(text) {
            Ok(()) => self.show_toast("Copied selection to clipboard", false),
            Err(err) => self.show_toast(err, true),
        }
    }

    pub(super) fn paste_clipboard_to_focused(&mut self) {
        use super::clipboard::TerminalClipboard;
        let Some(pane) = self.focused_input_pane_id() else {
            return;
        };
        match self.read_terminal_clipboard() {
            Ok(TerminalClipboard::Png(png)) => {
                self.review_png(pane, self.state.terminal_navigation(), "Clipboard PNG", png);
            }
            Ok(TerminalClipboard::Text(text)) if !text.is_empty() => {
                self.send_focused_terminal_input(|pane_id| UiCommand::Paste {
                    pane_id,
                    data: text.into_bytes(),
                });
            }
            Ok(_) => {}
            Err(error) => self.show_toast(error, true),
        }
    }

    pub(super) fn clicked_link(
        &self,
        role: PaneRole,
        col: u16,
        row: u16,
    ) -> Option<daedalus_ui::links::DetectedLink> {
        let pane = self.state.pane_at(role)?;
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
        if let Some(pane) = self.state.pane_at(role)
            && let Some(address) =
                daedalus_ui::links::terminal_address_at(pane.visible_rows(), row.into(), col.into())
        {
            if self
                .pointer
                .hovered_url
                .as_deref()
                .is_some_and(|shown| shown != address)
            {
                self.update_link_hover(Some(address));
                return;
            }
            self.peek_address(&address);
            return;
        }
        if let Some(pane) = self.state.pane_at(role)
            && let Some(path) =
                workspace_png_at(pane.visible_rows(), usize::from(row), usize::from(col))
        {
            if self
                .pointer
                .hovered_url
                .as_deref()
                .is_some_and(|shown| shown != path)
            {
                self.update_link_hover(Some(path));
                return;
            }
            self.request_image_preview(pane.summary.id, path);
            return;
        }
        let Some(link) = self.reviewed_clicked_link(role, col, row) else {
            return;
        };

        if let Err(err) = self.open_local_link(&link) {
            warn!(error = %err, link = ?link, "failed to open clicked link");
            self.show_toast(format!("Failed to open link: {err}"), true);
        }
    }

    fn focused_input_pane_id(&mut self) -> Option<PaneId> {
        if let Some(message) = self.state.terminal_input_notice() {
            self.show_toast(message, true);
            return None;
        }
        if self.state.image_preview_selected() {
            return None;
        }
        self.state.focused_pane_id().filter(|id| {
            self.state.panes.get(id).is_some_and(|pane| {
                !pane.in_copy_mode() && !matches!(pane.summary.status, PaneStatus::Exited { .. })
            })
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
            self.cancel_manual_history_anchors(pane_id);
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
        if self.state.active_overlay() != Some(daedalus_ui::state::ActiveOverlay::CloseTerminal)
            || self.state.terminal_close_modal.submitting
        {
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
                let session = modal.session();
                if self.send_command(UiCommand::ClosePaneFromDialog {
                    pane_id: target,
                    session,
                }) {
                    self.state.terminal_close_modal.start_submission();
                } else {
                    self.show_toast("Reconnect to close this terminal.", true);
                }
            }
            _ => {}
        }
        self.request_redraw();
    }

    pub(super) fn handle_terminal_action(&mut self, action: UiAction) {
        if self.state.image_preview_selected() {
            match action {
                UiAction::CloseTerminal => {
                    self.activate_session(crate::HitTarget::CloseImageTab);
                    return;
                }
                UiAction::ScrollPageUp | UiAction::ScrollPageDown | UiAction::ScrollToBottom => {
                    return;
                }
                _ => {}
            }
        }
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
                let older = action == UiAction::ScrollPageUp;
                if pane.in_copy_mode() {
                    let page = pane.history_page_rows() as isize;
                    self.scroll_pane(pane_id, if older { page } else { -page }, None);
                    return;
                }
                if let Some(offset) = pane.history_page_target(older) {
                    self.cancel_manual_history_anchors(pane_id);
                    if let Some(pane) = self.state.panes.get_mut(&pane_id) {
                        pane.set_scroll_offset(offset);
                    }
                    self.request_scrollback_if_needed(pane_id);
                    self.request_redraw();
                    return;
                }
                let page = (pane.history_page_rows() as isize - 1).max(1);
                let delta = if older { page } else { -page };
                self.scroll_pane(pane_id, delta, None);
            }
            UiAction::ScrollToBottom => {
                if let Some(pane_id) = self.state.focused_pane_id() {
                    self.cancel_manual_history_anchors(pane_id);
                    if let Some(pane) = self.state.panes.get_mut(&pane_id) {
                        if pane.in_copy_mode() {
                            self.scroll_pane(pane_id, isize::MIN, None);
                            return;
                        }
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
