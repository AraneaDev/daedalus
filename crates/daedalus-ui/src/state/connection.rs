use super::{AppState, ConnectionState};
use daedalus_proto::WorkspaceId;
use uuid::Uuid;

impl AppState {
    /// First half of a daemon disconnect: the resets that must land before
    /// the controller settles a confirmed agent board request. Returns that
    /// request, if any, so the controller can fail it.
    pub fn daemon_disconnecting(&mut self) -> Option<(WorkspaceId, Uuid)> {
        self.local_prompt.clear();
        self.settings.interrupt_terminal_launch();
        self.persistence_health = None;
        let board = &mut self.agent_board;
        board.deferred = None;
        board.refresh_queued = false;
        board.activity_refresh_pending = false;
        board.timeline_loading = false;
        if board.confirmed
            && let (Some(workspace), Some(ticket)) = (board.workspace, board.pending)
        {
            return Some((workspace, ticket));
        }
        None
    }

    /// Second half of a daemon disconnect: interrupts every pending state
    /// request and marks the connection as reconnecting.
    pub fn daemon_disconnected(&mut self) {
        for pane in self.panes.values_mut() {
            pane.clear_images();
        }
        self.inbox.disconnected();
        if self.toast.inbox_target.is_some() {
            self.toast = Default::default();
        }
        self.agent_board.disconnected();
        self.image_preview.pending = None;
        self.pending_widget_actions.clear();
        self.toast.widget_level = None;
        self.settings.interrupt_widget_refreshes();
        self.settings.fail_uncertain_preset_launch();
        self.settings.fail_pending_save(
            "Connection lost before the daemon confirmed the save. Reconnect and check the saved settings before retrying.".into(),
        );
        self.settings.interrupt_workspace_settings_save();
        self.settings
            .interrupt_status_update(self.active_workspace_id);
        self.settings.fail_pane_widget_save();
        if self.settings.custom.interrupt_previews() && self.settings.open {
            self.settings
                .show_error("Connection lost. Run the preview again when reconnected.");
        }
        if self.settings.custom.interrupt_template_import() && self.settings.open {
            self.settings
                .show_error("Connection lost. Check the template library before trying again.");
        }
        self.settings.template_library_disconnected();
        if self.settings.custom.cancel_widget_save(None) && self.settings.open {
            self.settings
                .show_error("Connection lost before the widget save was confirmed.");
        }
        self.daemon_features.image_session = None;
        if self.action_palette.image_upload.is_some() {
            self.action_palette.close();
        }
        self.task_views.verified.clear();
        self.task_views.supported = false;
        self.task_views.trees_supported = false;
        self.task_views.pending = None;
        self.task_views.refresh_at = None;
        if self.action_palette.task_picker.is_some() {
            self.action_palette.close();
        }
        self.daemon_features.recovery = false;
        self.daemon_features.automation = None;
        if self.action_palette.is_recovery() || self.action_palette.is_automation() {
            self.action_palette.close();
        }
        self.daemon_features.files = false;
        self.daemon_features.changes = false;
        self.daemon_features.commit_all = false;
        self.daemon_features.machine_commit = None;
        if self.action_palette.is_files() {
            self.action_palette.close();
        }
        self.daemon_features.workspace_activity = false;
        self.connection = ConnectionState::Reconnecting;
        self.workspace_list_loaded = false;
        let form = &mut self.workspace_form;
        form.finish_recent_refresh(form.session(), true);
        form.finish_submission(
            form.session(),
            Some("Connection lost. Check the workspace list before retrying.".into()),
        );
        let worktree = &mut self.worktree_modal;
        worktree.invalidate_preview();
        self.daemon_features.worktree_preview = false;
        // A successor daemon may lack target support. Never downgrade a reviewed request.
        if self.daemon_features.worktree_target && worktree.open {
            worktree.close();
        }
        self.daemon_features.worktree_target = false;
        worktree.finish_submission(
            worktree.session(),
            Some("The daemon did not confirm the worktree. Check existing checkouts before retrying.".into()),
        );
        let terminal = &mut self.terminal_close_modal;
        if let Some(pane) = terminal.target {
            terminal.fail_submission(
                pane,
                terminal.session(),
                "The daemon did not confirm closure. Check the terminal after reconnecting.".into(),
            );
        }
        if self.daemon_features.close_group {
            self.close_modal.close();
        }
        self.daemon_features.close_group = false;
        self.close_modal.submitting = false;
        if self.close_modal.team_read.take().is_some() {
            self.close_modal.team_unavailable = true;
        }
        self.stop_workspace_modal.close();
        if self.worktree_modal.discovery_pending {
            self.worktree_modal.discovery_pending = false;
            self.worktree_modal.discovery_error = Some("Reconnect to list worktrees.".into());
        }
        if let Some(search) = self.search.as_mut() {
            search.disconnected();
        }
        self.spawning_workspaces.clear();
    }
}
