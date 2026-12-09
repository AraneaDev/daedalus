use super::DaedalusApp;
use daedalus_proto::WorkspaceId;
use daedalus_ui::bridge::UiCommand;
use daedalus_ui::input::StopWorkspaceAction;
use daedalus_ui::state::{ActiveOverlay, ConnectionState};

impl DaedalusApp {
    pub(super) fn create_new_workspace(&mut self) {
        if self.setup_installer_is_running() {
            self.show_toast(
                "Finish or close the setup terminal before starting another workspace.",
                false,
            );
            return;
        }
        self.reset_setup_draft();
        let folder = self.folder_suggestion();
        self.state.workspace_form.begin(&folder);
        self.hide_open_recent_projects();
        self.refresh_recent_projects();
        self.state
            .workspace_form
            .set_focus(daedalus_ui::workspace_form::Control::Folder);
        self.state.close_search();
        self.request_redraw();
    }

    pub(super) fn refresh_recent_projects(&mut self) {
        if !self.state.workspace_form.begin_recent_refresh() {
            return;
        }
        let session = self.state.workspace_form.session();
        if !self.send_command(UiCommand::RefreshRecentProjects { session }) {
            self.state
                .workspace_form
                .finish_recent_refresh(session, true);
        }
        self.request_redraw();
    }

    pub(super) fn scroll_sidebar(
        &mut self,
        list: &daedalus_ui::sidebar_content::SidebarContent,
        offset: f32,
    ) {
        let offset = offset.clamp(0., list.max_scroll);
        if self.state.sidebar.scroll != offset {
            self.state.sidebar.scroll = offset;
            self.request_redraw();
        }
    }

    pub(super) fn toggle_sidebar_panel(
        &mut self,
        panel: daedalus_ui::sidebar_content::SidebarPanel,
    ) {
        use daedalus_ui::sidebar_content::SidebarRow;
        if self.state.active_workspace_id.is_none() {
            return;
        }
        self.state.sidebar.panels[panel.index()] = !self.state.sidebar.panels[panel.index()];
        if self
            .compute_current_layout()
            .is_some_and(|layout| layout.sidebar.is_none())
        {
            self.state.sidebar.override_panel = Some(true);
            self.sync_divider_layout();
            self.schedule_resize_flush();
        }
        if let Some(list) = self.sidebar_list()
            && let Some(index) = list
                .rows
                .iter()
                .position(|row| matches!(row, SidebarRow::Disclosure(kind, _) if *kind == panel))
        {
            self.state.sidebar.scroll = list.reveal(index);
        }
        self.request_redraw();
    }

    pub(super) fn switch_workspace_by(&mut self, delta: isize) {
        if let Some(next) = self.state.adjacent_workspace(delta) {
            if self.state.active_workspace_id == Some(next) {
                self.ensure_active_workspace_panes();
                self.request_redraw();
            } else {
                self.activate_workspace(next);
            }
        }
    }

    /// Opens the confirmation for stopping the active workspace's terminals and Compose
    /// containers. Nothing stops until the dialog is confirmed.
    pub(super) fn stop_active_workspace(&mut self) {
        let Some(workspace_id) = self.state.active_stoppable_workspace().map(|ws| ws.id) else {
            return;
        };
        if self.state.active_overlay().is_none() && self.state.can_stop_workspace(workspace_id) {
            self.pointer.end_drag();
            self.state.stop_workspace_modal.open(workspace_id);
            self.request_redraw();
        }
    }

    pub(super) fn stop_workspace_action(&mut self, action: StopWorkspaceAction) {
        if self.state.active_overlay() != Some(ActiveOverlay::StopWorkspace)
            || self.state.stop_workspace_modal.submitting
        {
            return;
        }
        let target = self
            .state
            .stop_workspace_modal
            .target
            .expect("visible stop workspace confirmation");
        let can_confirm = self.state.can_stop_workspace(target);
        let modal = &mut self.state.stop_workspace_modal;
        let action = match action {
            StopWorkspaceAction::Activate if modal.confirm_focused && can_confirm => {
                StopWorkspaceAction::Confirm
            }
            StopWorkspaceAction::Activate => StopWorkspaceAction::Cancel,
            action => action,
        };
        match action {
            StopWorkspaceAction::CycleFocus => {
                modal.confirm_focused = can_confirm && !modal.confirm_focused
            }
            StopWorkspaceAction::Focus(confirm) => modal.confirm_focused = can_confirm && confirm,
            StopWorkspaceAction::Cancel => modal.close(),
            StopWorkspaceAction::Confirm if can_confirm => {
                let session = modal.session();
                if self.send_command(UiCommand::StopWorkspace {
                    workspace_id: target,
                    session,
                }) {
                    self.state.stop_workspace_modal.start_submission();
                } else {
                    self.show_toast("Reconnect to stop this workspace.", true);
                }
            }
            _ => {}
        }
        self.request_redraw();
    }

    /// Asks the daemon to start the stopped active workspace and its terminals.
    pub(super) fn start_active_workspace(&mut self) {
        if self.state.connection != ConnectionState::Connected {
            return;
        }
        let Some(ws) = self.state.active_startable_workspace() else {
            return;
        };
        let workspace_id = ws.id;
        if self.send_command(UiCommand::StartWorkspace {
            workspace_id,
            default_agent: self.config.default_agent,
        }) {
            self.state.mark_workspace_spawning(workspace_id);
            self.request_redraw();
        }
    }

    /// Asks the daemon to move the active project group; it answers with a membership change.
    pub(super) fn move_project(&mut self, up: bool) {
        if let Some(repositories) = self.state.moved_project_order(up) {
            self.send_command(UiCommand::SetProjectOrder { repositories });
        }
    }

    pub(super) fn activate_workspace(&mut self, id: WorkspaceId) {
        self.state.clear_divider_focus();
        if self.state.active_workspace_id == Some(id) {
            self.resume_setup_installer_review(id);
            return;
        }
        if !self
            .state
            .workspaces
            .iter()
            .any(|workspace| workspace.id == id)
        {
            return;
        }
        let keep_board = daedalus_ui::agent_board::is_visible(&self.state);
        self.cancel_divider_drag();
        self.state.select_workspace(id);
        self.pointer.retire_selection_gestures(&self.state);
        if keep_board {
            self.open_agent_board();
            self.state.agent_board.focused =
                Some(daedalus_ui::agent_board::Action::WorkspacePicker);
        }
        self.resume_setup_installer_review(id);
        self.sync_bridge_workspace();
        self.prepare_active_workbench_layout();
        self.state.close_search();
        self.ensure_active_workspace_panes();
        self.reveal_active_workspace();
        self.schedule_resize_flush();
        self.request_redraw();
    }
}
