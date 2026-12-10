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
mod team_answers;
mod teams;

/// A board region that scrolls on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum BoardScrollRegion {
    NeedsYou,
    Team,
    Work,
    Conversation,
    Drawer,
}

impl BoardScrollRegion {
    pub(super) const ALL: [Self; 5] = [
        Self::NeedsYou,
        Self::Team,
        Self::Work,
        Self::Conversation,
        Self::Drawer,
    ];

    pub(super) fn region(self) -> daedalus_ui::agent_board::Region {
        use daedalus_ui::agent_board::Region;
        match self {
            Self::NeedsYou => Region::NeedsYou,
            Self::Team => Region::Team,
            Self::Work => Region::Work,
            Self::Conversation => Region::Conversation,
            Self::Drawer => Region::Drawer,
        }
    }

    pub(super) fn scroll(
        self,
        board: &daedalus_ui::agent_board::BoardLayout,
    ) -> Option<&daedalus_ui::agent_board::BoardScroll> {
        board.scroll(self.region())
    }

    /// Stores the offset a region was drawn or scrolled to. The conversation scrolled to
    /// its end keeps following it, so new entries arrive in view.
    pub(super) fn keep(
        self,
        panel: &mut daedalus_ui::agent_board::AgentBoard,
        offset: f32,
        max_offset: f32,
    ) {
        *self.offset(panel) = if self == Self::Conversation && offset >= max_offset {
            f32::INFINITY
        } else {
            offset
        };
    }

    /// The region's scroll offset, in logical pixels.
    pub(super) fn offset(self, panel: &mut daedalus_ui::agent_board::AgentBoard) -> &mut f32 {
        match self {
            Self::NeedsYou => &mut panel.needs_you_offset,
            Self::Team => &mut panel.team_offset,
            Self::Work => &mut panel.work_offset,
            Self::Conversation => &mut panel.conversation_offset,
            Self::Drawer => &mut panel.drawer_offset,
        }
    }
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
            panel.work_offset = 0.;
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
