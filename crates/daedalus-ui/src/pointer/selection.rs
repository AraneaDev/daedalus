use super::{DaedalusApp, PointerState, SelectionSurface, ViewportMetrics};
use daedalus_ui::selection::{CellPos, Selection, select_displayed_word_at};
use daedalus_ui::state::{ActiveOverlay, AppState, PaneViewState};
use std::time::{Duration, Instant};

const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(400);

impl SelectionSurface {
    fn of(pane: &PaneViewState) -> Self {
        Self {
            role: pane.summary.role,
            pane_id: pane.summary.id,
            history_generation: pane.history_generation(),
        }
    }
}

impl PointerState {
    pub(crate) fn retire_selection_gestures(&mut self, state: &AppState) {
        if self.drag_anchor.is_none() && self.last_click.is_none() {
            return;
        }
        let surface = if matches!(state.active_overlay(), None | Some(ActiveOverlay::Search))
            && !daedalus_ui::agent_board::is_visible(state)
        {
            state
                .focused_pane_id()
                .and_then(|id| state.panes.get(&id))
                .map(SelectionSurface::of)
        } else {
            None
        };
        if self
            .drag_anchor
            .is_some_and(|(owner, _)| Some(owner) != surface)
        {
            self.drag_anchor = None;
        }
        if self
            .last_click
            .is_some_and(|(_, owner, _, _)| Some(owner) != surface)
        {
            self.last_click = None;
        }
    }

    pub(super) fn select_at(
        &mut self,
        pane: &mut PaneViewState,
        col: u16,
        row: u16,
        rendered_rows: u16,
        now: Instant,
    ) {
        if pane.in_copy_mode() {
            if pane.copy_loss().is_some() {
                return;
            }
            if let Some(position) =
                daedalus_ui::selection::copy_position(pane.displayed_rows(), usize::from(row), col)
            {
                pane.selection = Some(Selection::new(position, position));
            }
            return;
        }
        let surface = SelectionSurface::of(pane);
        let rows = pane.displayed_rows();
        let rows = &rows[..rows.len().min(usize::from(rendered_rows))];
        if self
            .last_click
            .is_some_and(|(ts, prev_surface, prev_col, prev_row)| {
                now.duration_since(ts) <= DOUBLE_CLICK_WINDOW
                    && (prev_surface, prev_col, prev_row) == (surface, col, row)
            })
        {
            self.cancel_gestures();
            pane.selection = select_displayed_word_at(rows, usize::from(row), col);
        } else {
            self.last_click = Some((now, surface, col, row));
            self.drag_anchor = rows
                .get(usize::from(row))
                .map(|grid_row| (surface, CellPos::new(col, grid_row.abs_row)));
            pane.selection = None;
        }
    }
}

impl DaedalusApp {
    pub(crate) fn drag_selection(&mut self, metrics: ViewportMetrics) {
        self.pointer.retire_selection_gestures(&self.state);
        let Some((surface, anchor)) = self.pointer.drag_anchor else {
            return;
        };
        let (x, y) = self.pointer.position;
        let (cell_w, cell_h) = metrics.cell;
        let layout = self.layout_for(metrics);
        let Some(pane_rect) = layout.pane(self.state.focused_role) else {
            return;
        };

        let col = if cell_w > 0.0 {
            (((x - pane_rect.viewport.x) / cell_w).floor().max(0.0) as u16)
                .min(pane_rect.cols.saturating_sub(1))
        } else {
            0
        };
        let row = if cell_h > 0.0 {
            (((y - pane_rect.viewport.y) / cell_h).floor().max(0.0) as u16)
                .min(pane_rect.rows.saturating_sub(1))
        } else {
            0
        };

        if let Some(pane) = self.state.panes.get_mut(&surface.pane_id)
            && extend_selection(pane, anchor, col, row)
        {
            self.request_redraw();
        }
    }
}

fn extend_selection(pane: &mut PaneViewState, anchor: CellPos, col: u16, row: u16) -> bool {
    let Some(grid_row) = pane.visible_rows().get(row as usize) else {
        return false;
    };
    let head = CellPos::new(col, grid_row.abs_row);
    if head == anchor && pane.selection.is_none() {
        return false;
    }
    pane.selection = Some(Selection::new(anchor, head));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::{PaneId, PaneRole};

    #[test]
    fn a_second_click_selects_a_word_and_releases_the_drag_anchor() {
        use daedalus_proto::{Cell, GridRow, PaneStatus, PaneSummary, WorkspaceId};
        let id = PaneId::new();
        let role = PaneRole::Runner;
        let mut pane = PaneViewState::from_summary(PaneSummary {
            assignment_id: None,
            id,
            role,
            workspace_id: WorkspaceId::new(),
            status: PaneStatus::Idle,
            cols: 5,
            rows: 1,
            cwd: None,
            last_exit_code: None,
            has_failure_trace: false,
            tab_activity: None,
            launch_preset: None,
            default_shell_fallback: None,
            session_name: None,
            pinned: false,
            program_status: None,
            agent_state: None,
        });
        pane.viewport_rows.push(GridRow {
            images: Vec::new(),
            links: Vec::new(),
            wraps: false,
            wrap_column: None,
            row_index: 0,
            abs_row: 42,
            cells: "a cat"
                .chars()
                .map(|c| Cell {
                    text: c.to_string(),
                    ..Cell::default()
                })
                .collect(),
        });
        let mut pointer = PointerState::default();
        let first = Instant::now();
        pointer.select_at(&mut pane, 3, 0, 1, first);
        assert_eq!(
            pointer.drag_anchor,
            Some((SelectionSurface::of(&pane), CellPos::new(3, 42)))
        );
        let (_, anchor) = pointer.drag_anchor.unwrap();
        assert!(!extend_selection(&mut pane, anchor, 3, 0));
        assert!(extend_selection(&mut pane, anchor, 4, 0));
        assert_eq!(
            pane.selection,
            Some(Selection::new(anchor, CellPos::new(4, 42)))
        );
        pointer.end_drag();
        pointer.select_at(&mut pane, 3, 0, 1, first + DOUBLE_CLICK_WINDOW);
        assert_eq!(pointer.drag_anchor, None);
        assert_eq!(
            pane.selection,
            Some(Selection::new(CellPos::new(2, 42), CellPos::new(4, 42)))
        );
        pointer.select_at(&mut pane, 3, 0, 1, first + Duration::from_secs(2));
        assert!(pane.selection.is_none());
        assert!(pointer.drag_anchor.is_some());

        pointer.end_drag();
        let mut sibling = pane.clone();
        sibling.summary.id = PaneId::new();
        pointer.select_at(
            &mut sibling,
            3,
            0,
            1,
            first + Duration::from_secs(2) + DOUBLE_CLICK_WINDOW,
        );
        assert!(sibling.selection.is_none());
        assert_eq!(
            pointer.drag_anchor,
            Some((SelectionSurface::of(&sibling), CellPos::new(3, 42)))
        );
    }
}
