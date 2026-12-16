use super::DaedalusApp;
use daedalus_proto::PaneId;
use daedalus_ui::bridge::UiCommand;

impl DaedalusApp {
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
        if let Some(role) = self.state.position_of(pane_id)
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
        self.cancel_manual_history_anchors(pane_id);
        let Some(pane) = self.state.panes.get_mut(&pane_id) else {
            return;
        };
        if let Some(rows) = rendered_rows {
            pane.set_rendered_rows(rows);
        }
        if pane.in_copy_mode() {
            self.run_copy_action(pane_id, daedalus_ui::pane_view::CopyAction::Scroll(delta));
            self.request_redraw();
            return;
        }
        let delta = pane.scroll_shifted_live(delta);
        if delta > 0 && !pane.has_history_page_bounds() {
            // Older daemons omit history length from deltas. Let the daemon clamp the request.
            let offset = pane
                .requested_scroll_offset
                .max(pane.history_live_origin())
                .saturating_add(delta as usize);
            pane.set_scroll_offset(offset);
        } else if delta != 0 {
            pane.adjust_scroll_offset(delta);
        }
        self.request_scrollback_if_needed(pane_id);
        self.request_redraw();
    }

    pub(super) fn cancel_manual_history_anchors(&mut self, pane_id: PaneId) {
        self.cancel_find_anchor_for(pane_id);
        self.cancel_workspace_activity_anchor_for(pane_id);
    }
}
