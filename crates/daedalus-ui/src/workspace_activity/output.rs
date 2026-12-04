use crate::DaedalusApp;
use daedalus_proto::{PaneId, WorkspaceId};
use daedalus_ui::bridge::{AnchoredScrollback, UiCommand};

pub(super) struct OutputAnchor {
    workspace: WorkspaceId,
    navigation: u64,
    pane: PaneId,
    history_generation: u64,
    row: u64,
    request: Option<OutputRequest>,
    awaiting_snapshot: bool,
    retried_live: bool,
}

struct OutputRequest {
    ticket: u64,
    size: (u16, u16),
    count: usize,
}

impl DaedalusApp {
    pub(super) fn open_recorded_output(
        &mut self,
        workspace: WorkspaceId,
        pane: PaneId,
        history_generation: u64,
        row: u64,
    ) {
        self.workspace_activity.anchor = Some(OutputAnchor {
            workspace,
            navigation: self.state.terminal_navigation(),
            pane,
            history_generation,
            row,
            request: None,
            awaiting_snapshot: false,
            retried_live: false,
        });
        self.advance_workspace_activity_anchor();
    }

    fn activity_anchor_is_current(&self, anchor: &OutputAnchor) -> bool {
        self.state
            .launch_selection_is_current(anchor.workspace, anchor.navigation)
            && self.state.focused_pane_id() == Some(anchor.pane)
            && self.state.panes.contains_key(&anchor.pane)
    }

    pub(crate) fn cancel_workspace_activity_anchor(&mut self) {
        if let Some(anchor) = self.workspace_activity.anchor.take()
            && let Some(request) = anchor.request
            && let Some(pane) = self.state.panes.get_mut(&anchor.pane)
        {
            pane.fail_scrollback(request.ticket);
        }
    }

    pub(crate) fn cancel_workspace_activity_anchor_for(&mut self, pane: PaneId) {
        if self
            .workspace_activity
            .anchor
            .as_ref()
            .is_some_and(|anchor| anchor.pane == pane)
        {
            self.cancel_workspace_activity_anchor();
        }
    }

    pub(crate) fn workspace_activity_snapshot_finished(&mut self, pane: PaneId, available: bool) {
        if let Some(anchor) = &mut self.workspace_activity.anchor
            && anchor.pane == pane
            && anchor.awaiting_snapshot
        {
            if available {
                anchor.awaiting_snapshot = false;
            } else {
                self.cancel_workspace_activity_anchor();
                self.show_toast(
                    "Could not read the live terminal. Try opening the recording again.",
                    true,
                );
            }
        }
    }

    pub(crate) fn advance_workspace_activity_anchor(&mut self) {
        let Some(anchor) = self.workspace_activity.anchor.as_ref() else {
            return;
        };
        if !self.activity_anchor_is_current(anchor) {
            self.cancel_workspace_activity_anchor();
            return;
        }
        if anchor.request.is_some()
            || anchor.awaiting_snapshot
            || self.state.panes[&anchor.pane].grid_dimensions().is_none()
        {
            return;
        }
        let mut anchor = self.workspace_activity.anchor.take().unwrap();
        self.cancel_find_anchor_for(anchor.pane);
        self.configure_history_page(anchor.pane);
        let pane = self.state.panes.get_mut(&anchor.pane).unwrap();
        if pane.history_generation() != anchor.history_generation {
            self.show_toast("The terminal no longer retains that output.", true);
        } else if pane.reveal_live_row(anchor.row) {
            self.request_redraw();
        } else if self.anchored_scrollback_supported {
            let request = OutputRequest {
                ticket: pane.begin_anchored_scrollback(),
                size: (pane.summary.cols, pane.summary.rows),
                count: pane.history_page_rows(),
            };
            let sent = self.send_command(UiCommand::RequestScrollbackAt {
                pane_id: anchor.pane,
                ticket: request.ticket,
                abs_row: anchor.row,
                history_generation: anchor.history_generation,
                count: request.count,
            });
            anchor.request = Some(request);
            self.workspace_activity.anchor = Some(anchor);
            if !sent {
                self.cancel_workspace_activity_anchor();
                self.show_toast("Reconnect to open recorded terminal output.", true);
            }
        } else {
            self.show_toast("The terminal no longer retains that output.", true);
        }
    }

    pub(crate) fn is_workspace_activity_reply(&self, pane: PaneId, ticket: u64) -> bool {
        self.workspace_activity
            .anchor
            .as_ref()
            .is_some_and(|anchor| {
                anchor.pane == pane
                    && anchor
                        .request
                        .as_ref()
                        .is_some_and(|request| request.ticket == ticket)
            })
    }

    pub(crate) fn complete_workspace_activity_anchor(
        &mut self,
        result: Result<AnchoredScrollback, String>,
    ) {
        let mut anchor = self
            .workspace_activity
            .anchor
            .take()
            .expect("matching workspace activity anchor");
        let request = anchor
            .request
            .take()
            .expect("workspace activity anchor in flight");
        let current = self.activity_anchor_is_current(&anchor);
        self.configure_history_page(anchor.pane);
        let Some(pane) = self.state.panes.get_mut(&anchor.pane) else {
            return;
        };
        if !pane.fail_scrollback(request.ticket) || !current {
            return;
        }
        if request.size != (pane.summary.cols, pane.summary.rows)
            || request.count != pane.history_page_rows()
        {
            self.workspace_activity.anchor = Some(anchor);
            self.advance_workspace_activity_anchor();
            return;
        }
        if let Ok(page) = &result
            && page.history_generation == anchor.history_generation
            && pane.history_generation() == anchor.history_generation
            && let Some(offset) = page
                .page
                .map(|bounds| bounds.offset_from_bottom)
                .or(page.offset_from_bottom)
        {
            if offset == 0 {
                pane.scrollback_len = page.total_scrollback;
                if pane.reveal_live_row(anchor.row) {
                    return;
                }
                if !anchor.retried_live {
                    if self.send_command(UiCommand::RecoverSnapshot {
                        pane_id: anchor.pane,
                    }) {
                        anchor.retried_live = true;
                        anchor.awaiting_snapshot = true;
                        self.workspace_activity.anchor = Some(anchor);
                        return;
                    }
                    self.show_toast("Reconnect to open recorded terminal output.", true);
                    return;
                }
            } else {
                let page = result.unwrap();
                pane.show_anchored_history(page.total_scrollback, offset, page.rows, page.page);
                return;
            }
        }
        self.show_toast(
            result
                .err()
                .unwrap_or_else(|| "The terminal no longer retains that output.".into()),
            true,
        );
    }
}
