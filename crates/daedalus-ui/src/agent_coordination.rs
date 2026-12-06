use super::{DaedalusApp, ViewportMetrics};
use daedalus_ui::agent_board::{Action, Editor, PlanAction};
use std::time::Instant;
use uuid::Uuid;

mod a11y;
mod actions;
mod keyboard;
mod plans;
mod sync;
mod task_details;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum BoardScrollRegion {
    List,
    Inspector,
}

impl DaedalusApp {
    pub(super) fn open_agent_board(&mut self) {
        if !daedalus_ui::agent_board::is_visible(&self.state) {
            self.state.advance_terminal_navigation();
        }
        self.sync_agent_board_workspace();
        let terminal = self.state.focused_pane_id();
        let panel = &mut self.state.agent_board;
        if panel.visible != Some(true) {
            panel.return_to = terminal;
            panel.attention_return = None;
        }
        panel.visible = Some(true);
        panel.workspace_picker_return = None;
        panel.focused = Some(Action::Toggle);
        if panel.terminal_visit.is_none() {
            panel.list_offset = 0.;
        }
        panel.refresh_at = None;
        self.request_redraw();
    }

    pub(super) fn agent_board_action_at(&self, metrics: ViewportMetrics) -> Option<Action> {
        let layout = self.layout_for(metrics);
        let (x, y) = self.pointer.position;
        let board = layout.agent_board?;
        let painted = self.pointer.painted_agent_board.as_ref()?;
        if Some(painted.0) != self.state.active_workspace_id
            || painted.1.editor_session != board.editor_session
        {
            return None;
        }
        let button = painted.1.action_at(x, y)?;
        let current = board.action_at(x, y)?;
        if current.rect != button.rect
            || current.visible_rect() != button.visible_rect()
            || current.action != button.action
        {
            return None;
        }
        button.action.clone()
    }
}

fn close_goal_lead_picker_unless(editor: &mut Option<Editor>, action: &Action) {
    if let Some(editor) = editor
        && !matches!(
            action,
            Action::Plan(PlanAction::GoalLeadPicker(session) | PlanAction::SelectLead(session, _))
                if *session == editor.session
        )
    {
        editor.plan_lead_open = false;
    }
}
