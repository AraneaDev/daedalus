use super::DaedalusApp;
use daedalus_proto::PaneId;
use daedalus_ui::bridge::{AnchoredScrollback, UiCommand};
use daedalus_ui::input::{UiAction, filter_modal_text};
use daedalus_ui::state::{ConnectionState, SearchControl, SearchState};

pub(super) struct FindAnchor {
    pane_id: PaneId,
    ticket: u64,
    search_generation: u64,
    history_generation: u64,
    abs_row: u64,
    pane_size: (u16, u16),
    count: usize,
}

impl FindAnchor {
    fn matches_search(&self, search: &SearchState) -> bool {
        search.pane_id == self.pane_id
            && search.generation == self.search_generation
            && search
                .active_match()
                .is_some_and(|active| active.abs_row == self.abs_row)
    }
}

impl DaedalusApp {
    pub(super) fn cancel_find_anchor(&mut self) {
        if let Some(anchor) = self.pending_find_anchor.take()
            && let Some(pane) = self.state.panes.get_mut(&anchor.pane_id)
        {
            pane.fail_scrollback(anchor.ticket);
        }
    }

    pub(super) fn cancel_find_anchor_for(&mut self, pane_id: PaneId) {
        if self
            .pending_find_anchor
            .as_ref()
            .is_some_and(|anchor| anchor.pane_id == pane_id)
        {
            self.cancel_find_anchor();
        }
    }

    pub(super) fn retire_stale_find_anchor(&mut self) {
        if let Some(anchor) = self.pending_find_anchor.as_ref()
            && !self
                .state
                .search
                .as_ref()
                .is_some_and(|search| anchor.matches_search(search))
        {
            self.cancel_find_anchor();
        }
    }

    pub(super) fn complete_find_anchor(
        &mut self,
        pane_id: PaneId,
        ticket: u64,
        result: Result<AnchoredScrollback, String>,
    ) {
        if !self
            .pending_find_anchor
            .as_ref()
            .is_some_and(|anchor| anchor.pane_id == pane_id && anchor.ticket == ticket)
        {
            return;
        }
        let anchor = self
            .pending_find_anchor
            .take()
            .expect("matching Find anchor");
        self.configure_history_page(pane_id);
        let Some(pane) = self.state.panes.get_mut(&pane_id) else {
            return;
        };
        if !pane.fail_scrollback(ticket) || pane.history_generation() != anchor.history_generation {
            return;
        }
        let Some(search) = self
            .state
            .search
            .as_mut()
            .filter(|search| anchor.matches_search(search))
        else {
            return;
        };
        match result {
            Ok(page) if page.history_generation == anchor.history_generation => {
                if anchor.pane_size != (pane.summary.cols, pane.summary.rows)
                    || anchor.count != pane.history_page_rows()
                {
                    self.scroll_to_active_search_match();
                    return;
                }
                search.total_scrollback = page.total_scrollback;
                let offset = page
                    .page
                    .map(|bounds| bounds.offset_from_bottom)
                    .or(page.offset_from_bottom);
                match offset {
                    Some(0) => {
                        pane.scrollback_len = page.total_scrollback;
                        if !pane.reveal_live_row(anchor.abs_row) {
                            pane.reset_scroll();
                        }
                    }
                    Some(offset) => pane.show_anchored_history(
                        page.total_scrollback,
                        offset,
                        page.rows,
                        page.page,
                    ),
                    None => {
                        search.error = Some("This match is no longer available. Retry Find.".into())
                    }
                }
            }
            Ok(_) => search.error = Some("Terminal history changed. Retry Find.".into()),
            Err(message) => search.error = Some(message),
        }
    }

    pub(super) fn run_pane_search(&mut self) {
        self.cancel_find_anchor();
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
        self.cancel_find_anchor();
        let Some(ref search) = self.state.search else {
            return;
        };
        let pane_id = search.pane_id;
        self.cancel_workspace_activity_anchor_for(pane_id);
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
                if self.anchored_scrollback_supported {
                    let anchor = FindAnchor {
                        pane_id,
                        ticket: pane.begin_anchored_scrollback(),
                        search_generation: search.generation,
                        history_generation: pane.history_generation(),
                        abs_row: active.abs_row,
                        pane_size: (pane.summary.cols, pane.summary.rows),
                        count: page_rows,
                    };
                    let command = UiCommand::RequestScrollbackAt {
                        pane_id,
                        ticket: anchor.ticket,
                        abs_row: anchor.abs_row,
                        history_generation: anchor.history_generation,
                        count: anchor.count,
                    };
                    self.pending_find_anchor = Some(anchor);
                    if !self.send_command(command) {
                        self.cancel_find_anchor();
                        if let Some(search) = self.state.search.as_mut() {
                            search.error = Some("Reconnect to open this Find result.".into());
                        }
                    }
                    return;
                }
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
                self.cancel_find_anchor();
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
            UiAction::CopySearchQuery | UiAction::CutSearchQuery => {
                let Some(text) = self.state.search.as_ref().and_then(|search| {
                    let selection = search.selection();
                    (!selection.is_empty()).then(|| search.query[selection].to_owned())
                }) else {
                    return;
                };
                match self.write_clipboard_text(text) {
                    Ok(()) if action == UiAction::CutSearchQuery => {
                        self.handle_search_action(UiAction::SearchDelete);
                    }
                    Ok(()) => self.show_toast("Copied selection to clipboard", false),
                    Err(error) => self.show_toast(error, true),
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
                    search.focus_control(SearchControl::Query);
                    search.push_text(&text);
                    self.run_pane_search();
                    self.request_redraw();
                }
            }
            UiAction::SearchSelectAll => {
                if let Some(search) = self.state.search.as_mut() {
                    search.focus_control(SearchControl::Query);
                    search.select_all();
                    self.request_redraw();
                }
            }
            UiAction::SearchMove(movement, select) => {
                if let Some(search) = self.state.search.as_mut() {
                    search.focus_control(SearchControl::Query);
                    search.move_cursor(movement, select);
                    self.request_redraw();
                }
            }
            UiAction::SearchFocusControl(control) => {
                if let Some(search) = self.state.search.as_mut() {
                    search.focus_control(control);
                    self.request_redraw();
                }
            }
            UiAction::SearchCycleControl(backwards) => {
                if let Some(search) = self.state.search.as_mut() {
                    search.cycle_control(backwards);
                    self.request_redraw();
                }
            }
            UiAction::SearchActivateControl => {
                if let Some(action) = self
                    .state
                    .search
                    .as_ref()
                    .and_then(|search| search.focused_control().activation())
                {
                    self.handle_search_action(action);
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
            UiAction::SearchSubmit => {
                if self
                    .state
                    .search
                    .as_mut()
                    .is_some_and(|search| search.resubmit())
                {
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
                self.cancel_find_anchor();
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
