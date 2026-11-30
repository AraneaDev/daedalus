use super::DaedalusApp;
use daedalus_ui::bridge::UiCommand;
use daedalus_ui::input::{UiAction, filter_modal_text};
use daedalus_ui::state::ConnectionState;

impl DaedalusApp {
    pub(super) fn run_pane_search(&mut self) {
        let Some(search) = self
            .state
            .search
            .as_ref()
            .filter(|search| !search.query.is_empty())
        else {
            return;
        };
        let accepted = self.state.connection == ConnectionState::Connected
            && self.send_command(UiCommand::SearchPane {
                pane_id: search.pane_id,
                query: search.query.clone(),
                case_sensitive: search.case_sensitive,
                generation: search.generation,
            });
        if let Some(search) = self.state.search.as_mut() {
            if accepted {
                search.error = None;
            } else if search.error.is_none() {
                search.error = Some("Reconnect to search this terminal.".into());
            }
        }
    }

    pub(super) fn scroll_to_active_search_match(&mut self) {
        let Some(ref search) = self.state.search else {
            return;
        };
        let pane_id = search.pane_id;
        self.configure_history_page(pane_id);
        let Some(search) = &self.state.search else {
            return;
        };
        let Some(active) = search.active_match() else {
            return;
        };
        {
            let Some(pane) = self.state.panes.get_mut(&pane_id) else {
                return;
            };
            pane.scrollback_len = search.total_scrollback;
            let page_rows = pane.history_page_rows();
            let rendered_rows = if pane.scroll_offset == 0 {
                pane.rendered_live_rows()
            } else {
                page_rows
            };
            if pane
                .visible_rows()
                .iter()
                .take(rendered_rows)
                .any(|r| r.abs_row == active.abs_row)
            {
                pane.set_scroll_offset(pane.scroll_offset);
            } else if !pane.reveal_live_row(active.abs_row) {
                let viewport_rows = (pane.summary.rows as usize).max(1);
                let live_start = pane
                    .viewport_rows
                    .last()
                    .and_then(|r| r.abs_row.checked_add(1)?.checked_sub(viewport_rows as u64))
                    .max(Some(search.total_scrollback as u64));
                let target_offset = search
                    .target_scroll_offset_for_page(viewport_rows, page_rows, live_start)
                    .unwrap_or(0);
                pane.set_scroll_offset(target_offset);
            }
        }
        self.request_scrollback_if_needed(pane_id);
    }

    pub(super) fn handle_search_action(&mut self, action: UiAction) {
        match action {
            UiAction::ToggleSearch => {
                if let Some(pane_id) = self.state.focused_pane_id() {
                    self.state.toggle_search(pane_id);
                    if let Some(id) = self.state.active_workspace_id
                        && let Some(search) = &mut self.state.search
                    {
                        search.case_sensitive = self.preferences.workspace(id).search_case;
                    }
                    self.request_redraw();
                }
            }
            UiAction::PasteSearchQuery => {
                if let Some(text) = self
                    .clipboard_text()
                    .and_then(|text| filter_modal_text(&text, true))
                {
                    self.handle_ui_action(UiAction::SearchText(text));
                }
            }
            UiAction::SearchSetQuery(query) => {
                if let Some(search) = self.state.search.as_mut()
                    && search.set_query(query)
                {
                    self.run_pane_search();
                    self.request_redraw();
                }
            }
            UiAction::SearchText(text) => {
                if let Some(ref mut search) = self.state.search {
                    search.push_text(&text);
                    self.run_pane_search();
                    self.request_redraw();
                }
            }
            UiAction::SearchSelectAll => {
                if let Some(search) = self.state.search.as_mut() {
                    search.select_all();
                    self.request_redraw();
                }
            }
            UiAction::SearchMove(movement, select) => {
                if let Some(search) = self.state.search.as_mut() {
                    search.move_cursor(movement, select);
                    self.request_redraw();
                }
            }
            UiAction::SearchDelete => {
                if let Some(search) = self.state.search.as_mut()
                    && search.delete_char()
                {
                    self.run_pane_search();
                    self.request_redraw();
                }
            }
            UiAction::SearchBackspace => {
                if let Some(ref mut search) = self.state.search
                    && search.pop_char()
                {
                    self.run_pane_search();
                    self.request_redraw();
                }
            }
            UiAction::SearchToggleCase => {
                if let Some(ref mut search) = self.state.search {
                    search.toggle_case();
                    let case_sensitive = search.case_sensitive;
                    self.save_workspace_view(|view| view.search_case = case_sensitive);
                    self.run_pane_search();
                    self.request_redraw();
                }
            }
            UiAction::SearchNext
                if self
                    .state
                    .search
                    .as_ref()
                    .is_some_and(|search| search.error.is_some()) =>
            {
                self.run_pane_search();
                self.request_redraw();
            }
            UiAction::SearchNext => {
                if let Some(ref mut search) = self.state.search {
                    search.step_next();
                }
                self.scroll_to_active_search_match();
                self.request_redraw();
            }
            UiAction::SearchPrev => {
                if let Some(ref mut search) = self.state.search {
                    search.step_prev();
                }
                self.scroll_to_active_search_match();
                self.request_redraw();
            }
            UiAction::SearchCancel => {
                if self.state.search.is_some() {
                    self.state.advance_terminal_navigation();
                }
                self.state.close_search();
                self.request_redraw();
            }
            _ => unreachable!("action routed to the wrong handler"),
        }
    }
}
