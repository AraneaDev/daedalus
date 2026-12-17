use crate::state::WorkspaceView;
use daedalus_proto::WorkspaceId;
use daedalus_proto::agent_team::{self, WorktreeStatus};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CloseWorkspaceControl {
    Compose,
    Worktree,
    Force,
    #[default]
    Cancel,
    Confirm,
    /// "Remove {n} clean worktrees", for the team's worktrees. Numbered past the ids the
    /// dialog's other nodes use.
    TeamWorktrees = 7,
    Previous,
    Next,
}

impl CloseWorkspaceControl {
    pub const ALL: [Self; 8] = [
        Self::Previous,
        Self::Next,
        Self::Compose,
        Self::Worktree,
        Self::Force,
        Self::TeamWorktrees,
        Self::Cancel,
        Self::Confirm,
    ];

    pub fn enabled(self, modal: &CloseWorkspaceModalState, connected: bool) -> bool {
        modal.open
            && !modal.submitting
            && (!modal.reviewing_group()
                || matches!(
                    self,
                    Self::Cancel | Self::Confirm | Self::Next | Self::Previous
                ))
            && match self {
                Self::Previous => modal.group_index > 0,
                Self::Next => modal
                    .group
                    .as_ref()
                    .is_some_and(|group| modal.group_index + 1 < group.members.len()),
                Self::Compose => !modal.compose_teardown_unavailable,
                Self::Worktree => modal.is_worktree,
                Self::Force => modal.is_worktree && modal.is_dirty && modal.remove_worktree,
                Self::TeamWorktrees => modal.clean_team_worktrees() > 0,
                Self::Cancel => true,
                Self::Confirm => {
                    connected
                        && modal.workspace_id.is_some()
                        && modal.group_read.is_none()
                        && modal.team_read.is_none()
                        && modal
                            .group
                            .as_ref()
                            .is_none_or(|group| modal.group_index + 1 == group.members.len())
                }
            }
    }
}

/// State of the centered "Close Workspace" confirmation & worktree cleanup modal (`Ctrl+Shift+D` or sidebar `×`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CloseWorkspaceModalState {
    session: u64,
    pub group_read: Option<Uuid>,
    pub group: Option<daedalus_proto::CloseGroupPreview>,
    group_index: usize,
    focus: CloseWorkspaceControl,
    pub submitting: bool,
    pub open: bool,
    pub workspace_id: Option<WorkspaceId>,
    pub workspace_name: String,
    pub root_dir: std::path::PathBuf,
    pub branch: Option<String>,
    pub is_worktree: bool,
    pub is_dirty: bool,
    pub has_compose: bool,
    pub compose_teardown_unavailable: bool,
    pub compose_down: bool,
    pub remove_worktree: bool,
    pub force_remove_worktree: bool,
    /// The read of the workspace's team on its way, by ticket.
    pub team_read: Option<Uuid>,
    /// A team runs in the workspace; closing stops it first.
    pub team_running: bool,
    pub team_unavailable: bool,
    worktrees_unavailable: bool,
    /// The worktrees the workspace's teams made.
    pub team_worktrees: Vec<WorktreeStatus>,
    /// Remove the clean team worktrees once the workspace is closed. On by default.
    pub remove_clean_team_worktrees: bool,
}

impl CloseWorkspaceModalState {
    pub fn reviewing_group(&self) -> bool {
        self.group_read.is_some() || self.group.is_some()
    }

    pub fn review_group(&mut self, group: daedalus_proto::CloseGroupPreview) {
        self.session += 1;
        self.focus = CloseWorkspaceControl::Cancel;
        self.group_read = None;
        self.group = Some(group);
        self.group_index = 0;
        self.compose_down = false;
        self.remove_worktree = false;
        self.force_remove_worktree = false;
        self.team_read = None;
        self.team_unavailable = false;
        self.worktrees_unavailable = false;
        self.team_worktrees.clear();
        self.team_running = false;
        self.remove_clean_team_worktrees = false;
    }

    pub fn change_member(&mut self, next: bool) {
        let control = if next {
            CloseWorkspaceControl::Next
        } else {
            CloseWorkspaceControl::Previous
        };
        if control.enabled(self, true) {
            self.group_index = if next {
                self.group_index + 1
            } else {
                self.group_index - 1
            };
            if !self.focus.enabled(self, true) {
                self.focus = CloseWorkspaceControl::Cancel;
            }
        }
    }

    pub fn group_lines(&self) -> Vec<String> {
        let Some(group) = &self.group else {
            return vec!["Checking linked workspaces…".into()];
        };
        let member = &group.members[self.group_index];
        let running = member
            .panes
            .iter()
            .filter(|pane| pane.status.process_label().is_some() || pane.root_pid.is_some())
            .count();
        let busy = member
            .panes
            .iter()
            .filter(|pane| pane.status == daedalus_proto::PaneStatus::Busy)
            .count();
        let kind = if member.id == group.primary {
            "Primary"
        } else if member.deferred {
            "Deferred"
        } else {
            "Linked"
        };
        let team = member.team.as_ref().map_or_else(
            || "No team".into(),
            |team| format!("Stop team {}", team.name),
        );
        vec![
            format!(
                "{} of {} · {} · {}",
                self.group_index + 1,
                group.members.len(),
                kind,
                member.name
            ),
            member.root.display().to_string(),
            format!("Terminals to stop: {running} · Busy: {busy}"),
            team,
            "Keep checkouts, branches and Compose".into(),
        ]
    }

    pub fn target_context(&self) -> String {
        let path = self.root_dir.display();
        match &self.branch {
            Some(branch) if !self.root_dir.as_os_str().is_empty() => format!("{branch} · {path}"),
            Some(branch) => branch.clone(),
            None => path.to_string(),
        }
    }

    pub fn impact(&self) -> String {
        let compose = if self.compose_down {
            "Stop Compose"
        } else {
            "Compose unchanged"
        };
        if !self.is_worktree {
            return compose.into();
        }
        let checkout = match (
            self.remove_worktree,
            self.is_dirty,
            self.force_remove_worktree,
        ) {
            (false, _, _) => "Keep checkout",
            (true, false, _) => "Remove checkout",
            (true, true, false) => "Removal needs confirmation",
            (true, true, true) => "Remove dirty checkout",
        };
        format!("{compose} · {checkout}")
    }
    pub fn focused_control(&self, connected: bool) -> Option<CloseWorkspaceControl> {
        [self.focus, CloseWorkspaceControl::Cancel]
            .into_iter()
            .find(|control| control.enabled(self, connected))
    }

    pub fn focus_control(&mut self, control: CloseWorkspaceControl, connected: bool) {
        if control.enabled(self, connected) {
            self.focus = control;
        }
    }

    pub fn cycle_focus(&mut self, backwards: bool, connected: bool) {
        let Some(current) = self.focused_control(connected) else {
            return;
        };
        let available: Vec<_> = CloseWorkspaceControl::ALL
            .into_iter()
            .filter(|control| control.enabled(self, connected))
            .collect();
        let index = available
            .iter()
            .position(|&control| control == current)
            .unwrap_or_default();
        let step = if backwards { available.len() - 1 } else { 1 };
        self.focus = available[(index + step) % available.len()];
    }

    pub fn session(&self) -> u64 {
        self.session
    }

    pub fn can_stop_compose(ws: &WorkspaceView) -> bool {
        ws.compose_teardown_available != Some(false)
    }

    pub(in crate::state) fn update_compose_availability(&mut self, available: bool) {
        self.compose_teardown_unavailable = !available;
        self.compose_down &= available;
    }

    pub(in crate::state) fn refresh_workspace(&mut self, workspace: &WorkspaceView) {
        let is_worktree = workspace.git_status.is_some_and(|git| git.is_worktree);
        let is_dirty = workspace.git_status.is_some_and(|git| git.dirty);
        let checkout_changed = workspace.root_dir != self.root_dir;
        if checkout_changed
            || is_worktree != self.is_worktree
            || is_dirty != self.is_dirty
            || workspace.git_branch != self.branch
        {
            self.force_remove_worktree = false;
        }
        self.root_dir.clone_from(&workspace.root_dir);
        self.branch.clone_from(&workspace.git_branch);
        self.is_worktree = is_worktree;
        self.is_dirty = is_dirty;
        self.remove_worktree &= is_worktree && !checkout_changed;
        self.update_compose_availability(Self::can_stop_compose(workspace));
    }

    /// Opens the modal populated with defaults for `ws`.
    pub fn open_for_workspace(&mut self, ws: &WorkspaceView) {
        self.close();
        self.session += 1;
        self.focus = CloseWorkspaceControl::Cancel;
        self.submitting = false;
        self.open = true;
        self.workspace_id = Some(ws.id);
        self.workspace_name = ws.name.clone();
        self.root_dir = ws.root_dir.clone();
        self.branch = ws.git_branch.clone();
        self.is_worktree = ws.git_status.map(|g| g.is_worktree).unwrap_or(false);
        self.is_dirty = ws.git_status.map(|g| g.dirty).unwrap_or(false);
        self.has_compose = ws.compose_project_name.is_some();
        self.compose_down = ws.compose_teardown_available.unwrap_or(self.has_compose);
        self.update_compose_availability(Self::can_stop_compose(ws));
        self.remove_worktree = false;
        self.force_remove_worktree = false;
        self.team_read = None;
        self.team_running = false;
        self.team_worktrees.clear();
        self.remove_clean_team_worktrees = true;
    }

    /// Takes in the read of the workspace's team, if it is the one this dialog asked for.
    pub fn receive_team(
        &mut self,
        ticket: Uuid,
        team_running: Option<bool>,
        worktrees: Result<Vec<WorktreeStatus>, String>,
    ) -> bool {
        if !self.open || self.team_read != Some(ticket) {
            return false;
        }
        self.team_read = None;
        self.team_running = team_running.unwrap_or(false);
        self.team_unavailable = team_running.is_none();
        self.worktrees_unavailable = worktrees.is_err();
        // A list that could not be read offers nothing to remove.
        self.team_worktrees = worktrees.unwrap_or_default();
        true
    }

    /// How many team worktrees closing would remove: the clean ones.
    pub fn clean_team_worktrees(&self) -> usize {
        self.team_worktrees
            .iter()
            .filter(|status| agent_team::is_clean(status))
            .count()
    }

    pub fn reviewed_team_worktrees(&self) -> Vec<agent_team::ReviewedWorktree> {
        self.team_worktrees
            .iter()
            .filter(|status| self.remove_clean_team_worktrees && agent_team::is_clean(status))
            .map(agent_team::ReviewedWorktree::from)
            .collect()
    }

    /// The checkbox's label, when there are clean worktrees to remove.
    pub fn team_worktrees_label(&self) -> Option<String> {
        let clean = self.clean_team_worktrees();
        (clean > 0).then(|| agent_team::remove_clean_worktrees(clean))
    }

    /// What the dialog says under the team checkbox: that ignored files go with the
    /// worktrees it removes.
    pub fn team_ignored_note(&self) -> Option<&'static str> {
        let clean = self.clean_team_worktrees();
        (clean > 0).then(|| agent_team::ignored_files_deleted(clean))
    }

    /// What the dialog says above the team checkbox: that the team stops first.
    pub fn team_note(&self) -> Option<&'static str> {
        if self.team_read.is_some() {
            Some("Checking team status…")
        } else if self.team_unavailable {
            Some("Team status unavailable. Closing stops any running team.")
        } else if self.worktrees_unavailable && self.team_running {
            Some("Stops the team. Worktrees could not be checked and will stay.")
        } else if self.worktrees_unavailable {
            Some("Team worktrees could not be checked and will stay.")
        } else {
            self.team_running.then_some(agent_team::CLOSE_STOPS_TEAM)
        }
    }

    /// One line per team worktree kept for its uncommitted changes.
    pub fn kept_team_worktrees(&self) -> Vec<String> {
        self.team_worktrees
            .iter()
            .filter(|status| status.uncommitted > 0 || status.ahead > 0)
            .map(|status| {
                agent_team::worktree_kept(
                    &status.agent,
                    status.uncommitted,
                    status.ahead,
                    &status.base_branch,
                )
            })
            .collect()
    }

    /// How many rows the team part of the dialog takes.
    pub fn team_rows(&self) -> usize {
        usize::from(self.team_note().is_some())
            + 2 * usize::from(self.clean_team_worktrees() > 0)
            + self.kept_team_worktrees().len()
    }

    pub fn toggle_team_worktrees(&mut self) {
        if self.reviewing_group() {
            return;
        }
        if !self.submitting && self.clean_team_worktrees() > 0 {
            self.remove_clean_team_worktrees = !self.remove_clean_team_worktrees;
        }
    }

    pub fn close(&mut self) {
        *self = Self {
            session: self.session,
            ..Self::default()
        };
    }

    pub fn toggle_compose(&mut self) {
        if self.reviewing_group() {
            return;
        }
        if !self.submitting && !self.compose_teardown_unavailable {
            self.compose_down = !self.compose_down;
        }
    }

    pub fn toggle_worktree(&mut self) {
        if self.reviewing_group() {
            return;
        }
        if self.submitting || !self.is_worktree {
            return;
        }
        self.remove_worktree = !self.remove_worktree;
        if !self.remove_worktree {
            self.force_remove_worktree = false;
        }
    }

    pub fn toggle_force(&mut self) {
        if self.reviewing_group() {
            return;
        }
        if !self.submitting && self.is_worktree && self.is_dirty && self.remove_worktree {
            self.force_remove_worktree = !self.force_remove_worktree;
        }
    }
}
