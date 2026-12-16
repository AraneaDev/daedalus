use super::DaedalusApp;
use daedalus_ui::bridge::{UiCommand, WorktreeReview};
use daedalus_ui::state::{ConnectionState, WorktreeControl};

impl DaedalusApp {
    pub(super) fn open_worktree_modal(&mut self) {
        let workspace = self.state.active_workspace();
        let repository = workspace
            .map(|workspace| workspace.root_dir.clone())
            .unwrap_or_else(|| self.folder_suggestion());
        let source_branch = workspace.and_then(|workspace| workspace.git_branch.clone());
        self.state.open_worktree_modal();
        self.state.worktree_modal.repository = Some(repository);
        self.state.worktree_modal.source_branch = source_branch;
        self.refresh_worktree_preview();
        self.discover_worktrees();
        self.request_redraw();
    }

    pub(super) fn worktree_list_layout(
        &self,
        metrics: super::ViewportMetrics,
    ) -> daedalus_ui::layout::overlays::WorktreeListLayout {
        let worktree = &self.state.worktree_modal;
        daedalus_ui::layout::overlays::WorktreeListLayout::for_view(
            metrics.size.width as f32,
            metrics.size.height as f32,
            metrics.scale_factor,
            worktree.worktrees.len(),
            worktree.checkout_scroll,
        )
        .1
    }

    pub(super) fn refresh_worktree_preview(&mut self) {
        let modal = &mut self.state.worktree_modal;
        if !(self.state.daemon_features.worktree_preview
            || self.state.daemon_features.worktree_target)
            || !modal.open
            || modal.submitting
            || self.state.connection != ConnectionState::Connected
        {
            return;
        }
        let Some(repo_dir) = modal.repository.clone() else {
            return;
        };
        let ticket = modal.begin_preview();
        let branch = modal.branch_input.trim().to_owned();
        if branch.is_empty() {
            return;
        }
        let parent = if self.state.daemon_features.worktree_preview {
            self.preferences.worktree_parent()
        } else {
            None
        };
        let target = self
            .state
            .daemon_features
            .worktree_target
            .then(|| modal.target(parent.clone()));
        if !self.send_command(UiCommand::PreviewWorktree {
            ticket,
            repo_dir,
            branch,
            parent,
            target,
        }) {
            self.state.worktree_modal.finish_preview(
                ticket,
                Err("Could not check the destination. Edit the branch to retry.".into()),
            );
        }
    }

    pub(super) fn discover_worktrees(&mut self) {
        if !self.state.daemon_features.worktree_discovery
            || self.state.connection != ConnectionState::Connected
            || self.state.worktree_modal.discovery_pending
        {
            return;
        }
        let Some(repo_dir) = self.state.worktree_modal.repository.clone() else {
            return;
        };
        let session = self.state.worktree_modal.session();
        if self.send_command(UiCommand::DiscoverWorktrees { session, repo_dir }) {
            let modal = &mut self.state.worktree_modal;
            modal.discovery_pending = true;
            modal.discovery_error = None;
            modal.worktrees.clear();
            modal.reset_checkouts();
        }
    }

    pub(super) fn open_existing_worktree(&mut self, path: Option<std::path::PathBuf>) {
        let modal = &self.state.worktree_modal;
        if self.state.connection != ConnectionState::Connected || !modal.open || modal.submitting {
            return;
        }
        let worktree = match path {
            Some(path) => modal.worktrees.iter().find(|tree| tree.path == path),
            None => modal.selected_worktree(),
        };
        let Some(worktree) = worktree else {
            return;
        };
        if let Some(id) = self
            .state
            .workspaces
            .iter()
            .find(|workspace| workspace.root_dir == worktree.path)
            .map(|workspace| workspace.id)
        {
            self.state.worktree_modal.close();
            self.activate_workspace(id);
        } else {
            let root_dir = worktree.path.clone();
            let name = root_dir
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("Git worktree")
                .to_owned();
            if self.send_command(UiCommand::CreateWorkspace {
                root_dir,
                name,
                agent_preset: self.config.default_agent,
            }) {
                self.state.worktree_modal.close();
            }
        }
        self.request_redraw();
    }

    pub(super) fn activate_worktree_focus(&mut self) {
        match self.state.worktree_modal.focus {
            WorktreeControl::Branch
            | WorktreeControl::Base
            | WorktreeControl::Path
            | WorktreeControl::Intent
            | WorktreeControl::Create => self.submit_worktree_modal(),
            WorktreeControl::Checkouts if self.state.worktree_modal.discovery_error.is_some() => {
                self.discover_worktrees()
            }
            WorktreeControl::Checkouts => self.open_existing_worktree(None),
            WorktreeControl::Cancel => self.state.worktree_modal.close(),
        }
        self.request_redraw();
    }

    pub(super) fn submit_worktree_modal(&mut self) {
        let modal = &self.state.worktree_modal;
        if self.state.connection != ConnectionState::Connected || !modal.open || modal.submitting {
            return;
        }
        let Some(repo_dir) = self.state.worktree_modal.repository.clone() else {
            return;
        };
        let Some(branch) = self.state.worktree_modal.branch_for_submit() else {
            self.state.worktree_modal.focus = WorktreeControl::Branch;
            self.request_redraw();
            return;
        };
        let modal = &self.state.worktree_modal;
        if !self.state.can_create_worktree() {
            return;
        }
        let parent = if self.state.daemon_features.worktree_preview {
            self.preferences.worktree_parent()
        } else {
            None
        };
        let preview = modal.review().cloned();
        let changed = match &preview {
            Some(WorktreeReview::Target { target, .. }) => *target != modal.target(parent),
            Some(WorktreeReview::Destination(destination)) => destination.parent != parent,
            None => false,
        };
        if changed {
            self.refresh_worktree_preview();
            self.request_redraw();
            return;
        }
        if self.send_command(UiCommand::CreateWorktreeWorkspace {
            preview,
            session: self.state.worktree_modal.session(),
            repo_dir,
            branch,
            intent: self.state.worktree_modal.intent,
            default_agent: self.config.default_agent,
        }) {
            self.state.worktree_modal.start_submission();
        }
        self.request_redraw();
    }
}
