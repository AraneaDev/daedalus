//! Device-local display titles. Shared names stay available for identity and fallback.
use super::{AppState, PaneViewState, WorkspaceView};
use daedalus_proto::types::PaneTabActivity;
use daedalus_proto::{PaneId, PaneStatus, PaneSummary, ProgramState, actions_v2::TerminalTask};

fn working(view: &PaneViewState) -> bool {
    let pane = &view.summary;
    if pane.status != PaneStatus::Idle {
        return pane.status == PaneStatus::Busy;
    }
    if pane
        .program_status
        .is_some_and(|s| s.state == ProgramState::Working)
    {
        return true;
    }
    // A sequenced grid can also clear activity. Never resurrect an older
    // membership spinner when the latest delta carries no activity.
    let current =
        PaneTabActivity::from_terminal(pane.status, pane.agent_state, view.activity.as_ref());
    if view.grid_received || view.activity.is_some() {
        return current.working_frame.is_some();
    }
    // Before the first grid, a real spinner may only be in the summary.
    // The synthetic thinking dot is already covered by the current agent state.
    current.working_frame.is_some()
        || pane
            .tab_activity
            .and_then(|activity| activity.working_frame)
            .is_some_and(|frame| frame != '•' || pane.agent_state.is_none())
}

fn with_folder(ws: &WorkspaceView, pane: &PaneSummary, base: String) -> String {
    let Some(folder) = pane
        .cwd
        .as_ref()
        .filter(|cwd| **cwd != ws.root_dir)
        .and_then(|cwd| cwd.file_name())
        .and_then(|name| name.to_str())
        .filter(|name| {
            !name.chars().any(|c| {
                c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
        })
    else {
        return base;
    };
    format!("{base} · {}", folder.chars().take(40).collect::<String>())
}

impl AppState {
    pub(super) fn activity_title(
        &self,
        ws: &WorkspaceView,
        pane: &PaneSummary,
        base: String,
    ) -> String {
        if self.panes.get(&pane.id).is_some_and(working) {
            with_folder(ws, pane, base)
        } else {
            base
        }
    }

    fn live_title(&self, ws: &WorkspaceView, members: Option<&[PaneId]>, fallback: &str) -> String {
        let Some(pane) = ws
            .panes
            .iter()
            .filter_map(|id| self.panes.get(id))
            .find(|p| members.is_none_or(|ids| ids.contains(&p.summary.id)) && working(p))
        else {
            return fallback.to_owned();
        };
        let pane = &pane.summary;
        let base = self.session_name(pane.id).unwrap_or(pane.role.label());
        format!("{} · Running", with_folder(ws, pane, base.to_owned()))
    }

    pub fn workspace_title(&self, ws: &WorkspaceView) -> String {
        match self
            .titles
            .get(&ws.id)
            .and_then(|titles| titles.workspace.as_deref())
        {
            None => ws.name.clone(),
            Some("") => self.live_title(ws, None, &ws.name),
            Some(name) => name.to_owned(),
        }
    }

    pub fn rail_title(&self, ws: &WorkspaceView) -> String {
        let mut title = self.workspace_title(ws);
        if title != ws.name {
            title.push_str(" · ");
            title.push_str(&ws.name);
        }
        title
    }

    pub fn task_title(&self, tab: &TerminalTask) -> String {
        if let Some(ws) = self.active_workspace()
            && self
                .titles
                .get(&ws.id)
                .and_then(|titles| titles.automatic_tasks.get(&tab.id))
                == Some(&tab.name)
        {
            return self.live_title(ws, Some(&tab.panes), &tab.name);
        }
        tab.name.clone()
    }
}
