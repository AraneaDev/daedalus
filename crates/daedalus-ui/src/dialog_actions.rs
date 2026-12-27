use super::DaedalusApp;
use daedalus_proto::WorkspaceId;
use daedalus_ui::bridge::UiCommand;
use daedalus_ui::input::UiAction;
use daedalus_ui::state::{ConnectionState, SessionAction, WorktreeControl};

impl DaedalusApp {
    pub(super) fn open_close_modal_for_workspace(&mut self, workspace_id: WorkspaceId) {
        if self.state.open_close_modal_for_workspace(workspace_id) {
            if self.state.daemon_features.close_group {
                let ticket = uuid::Uuid::new_v4();
                self.state.close_modal.group_read = Some(ticket);
                if !self.send_command(UiCommand::PreviewCloseGroup {
                    id: workspace_id,
                    ticket,
                }) {
                    self.state.close_modal.close();
                }
            } else {
                self.read_close_workspace_team(workspace_id);
            }
            self.request_redraw();
        }
    }

    pub(super) fn receive_close_group(
        &mut self,
        ticket: uuid::Uuid,
        result: Result<Option<daedalus_proto::CloseGroupPreview>, String>,
    ) {
        let modal = &mut self.state.close_modal;
        let Some(id) = modal.workspace_id else { return };
        if !modal.open || modal.group_read != Some(ticket) {
            return;
        }
        modal.group_read = None;
        match result {
            Ok(None) => self.read_close_workspace_team(id),
            Ok(Some(group))
                if group.primary == id
                    && group.members.len() > 1
                    && group.members.iter().any(|member| member.id == id) =>
            {
                modal.review_group(group)
            }
            other => {
                modal.close();
                self.show_toast(
                    other
                        .err()
                        .unwrap_or_else(|| "Invalid linked workspace review.".into()),
                    true,
                );
            }
        }
        self.request_redraw();
    }

    /// Reads the team of the workspace being closed, so the dialog can say the team stops
    /// first and offer to remove its clean worktrees.
    fn read_close_workspace_team(&mut self, workspace_id: WorkspaceId) {
        self.state.close_modal.team_unavailable = true;
        if self.state.connection != ConnectionState::Connected {
            return;
        }
        let ticket = uuid::Uuid::new_v4();
        if self.send_command(UiCommand::CloseWorkspaceTeam {
            workspace_id,
            ticket,
        }) {
            self.state.close_modal.team_read = Some(ticket);
        }
    }

    pub(super) fn receive_close_workspace_team(
        &mut self,
        workspace_id: WorkspaceId,
        ticket: uuid::Uuid,
        team_running: Option<bool>,
        worktrees: Result<Vec<daedalus_proto::agent_team::WorktreeStatus>, String>,
    ) {
        if self.state.close_modal.workspace_id == Some(workspace_id)
            && self
                .state
                .close_modal
                .receive_team(ticket, team_running, worktrees)
        {
            self.request_redraw();
        }
    }

    pub(super) fn confirm_close_workspace(&mut self) {
        let Some(id) = self.state.close_modal.workspace_id else {
            self.state.close_modal.close();
            self.request_redraw();
            return;
        };
        if !daedalus_ui::state::CloseWorkspaceControl::Confirm
            .enabled(&self.state.close_modal, true)
        {
            return;
        }
        if self.state.connection != ConnectionState::Connected {
            self.request_redraw();
            return;
        }
        let Some(workspace) = self.state.workspaces.iter().find(|ws| ws.id == id) else {
            self.state.close_modal.close();
            self.request_redraw();
            return;
        };
        if let Some(preview) = self.state.close_modal.group.clone() {
            self.state.close_modal.submitting =
                self.send_command(UiCommand::CloseWorkspaceGroup { preview });
            self.request_redraw();
            return;
        }
        if self.state.close_modal.remove_worktree
            && self.state.close_modal.is_dirty
            && !self.state.close_modal.force_remove_worktree
        {
            self.state
                .close_modal
                .focus_control(daedalus_ui::state::CloseWorkspaceControl::Force, true);
            self.request_redraw();
            return;
        }
        let compose_down = self.state.close_modal.compose_down
            && daedalus_ui::state::CloseWorkspaceModalState::can_stop_compose(workspace);
        let remove_worktree = self.state.close_modal.remove_worktree;
        let force_remove_worktree = self.state.close_modal.force_remove_worktree;
        let reviewed_team_worktrees = self.state.close_modal.reviewed_team_worktrees();
        self.state.close_modal.submitting = self.send_command(UiCommand::CloseWorkspace {
            id,
            compose_down,
            remove_worktree,
            force_remove_worktree,
            reviewed_team_worktrees,
        });
        self.request_redraw();
    }

    pub(super) fn toggle_action_palette(&mut self) {
        if self.state.action_palette.open {
            self.state.action_palette.close();
        } else {
            self.pointer.end_drag();
            self.state.open_action_palette();
        }
        self.request_redraw();
    }

    pub(super) fn handle_dialog_action(&mut self, action: UiAction) {
        match action {
            UiAction::ToggleActionPalette => self.toggle_action_palette(),
            UiAction::ToggleCommandPalette => {
                if self.state.action_palette.open && self.state.action_palette.global {
                    self.state.action_palette.close();
                } else {
                    self.pointer.end_drag();
                    self.state.open_action_palette();
                    self.state.action_palette.global = true;
                    self.state.action_palette.commands = self.state.global_palette_commands();
                    self.state.action_palette.context =
                        (self.state.active_workspace_id, self.state.focused_pane_id());
                }
                self.request_redraw();
            }
            UiAction::CommandPaletteText(ref text) if self.state.action_palette.has_query() => {
                self.state.edit_palette_query(Some(text));
                self.request_redraw();
            }
            UiAction::CommandPaletteBackspace if self.state.action_palette.has_query() => {
                self.state.edit_palette_query(None);
                self.request_redraw();
            }
            UiAction::CommandPaletteSetQuery(query) if self.state.action_palette.has_query() => {
                self.state.set_palette_query(query);
                self.request_redraw();
            }
            UiAction::CommandPaletteFocusQuery if self.state.action_palette.has_query() => {
                self.state.action_palette.query_focused = true;
                self.request_redraw();
            }
            UiAction::CommandPaletteCycleFocus if self.state.action_palette.has_query() => {
                let palette = &mut self.state.action_palette;
                if !palette.commands.is_empty()
                    || palette
                        .session_actions
                        .as_ref()
                        .is_some_and(|rows| !rows.is_empty())
                {
                    palette.query_focused = !palette.query_focused;
                    self.request_redraw();
                }
            }
            UiAction::CommandPaletteText(_)
            | UiAction::CommandPaletteBackspace
            | UiAction::CommandPaletteSetQuery(_)
            | UiAction::CommandPaletteFocusQuery
            | UiAction::CommandPaletteCycleFocus => {}
            UiAction::ActionPaletteUp | UiAction::ActionPaletteDown => {
                self.state.inbox.notice = None;
                self.state.inbox.opening = None;
                let count = self.state.palette_len();
                if count > 0 {
                    self.state.action_palette.query_focused = false;
                }
                if action == UiAction::ActionPaletteUp {
                    self.state.action_palette.move_up(count);
                } else {
                    self.state.action_palette.move_down(count);
                }
                self.request_redraw();
            }
            UiAction::ActionPaletteBoundary { end } if !self.state.action_palette.global => {
                let count = self.state.palette_len();
                self.state.action_palette.selected_index =
                    if end { count.saturating_sub(1) } else { 0 };
                self.request_redraw();
            }
            UiAction::ActionPaletteConfirm => self.confirm_workspace_action(),
            UiAction::ActionPaletteCancel => {
                if self.state.action_palette.inbox_password.is_some() {
                    self.invalidate_input();
                }
                let origin = self.state.action_palette.workspace_launch_origin;
                self.state.action_palette.close();
                if let Some((workspace, action)) = origin
                    && self.state.active_workspace_id == Some(workspace)
                    && self.state.connection == ConnectionState::Connected
                {
                    self.open_workspace_actions();
                    self.state
                        .action_palette
                        .select_session(&SessionAction::Workspace { workspace, action });
                }
                self.request_redraw();
            }
            UiAction::ToggleAgentPicker => {
                if self.state.picker.open {
                    self.state.picker.close();
                    self.request_redraw();
                } else {
                    self.open_agent_picker();
                }
            }
            UiAction::ToggleWorktreeModal => {
                if self.state.worktree_modal.open {
                    self.state.worktree_modal.close();
                    self.request_redraw();
                } else {
                    self.open_worktree_modal();
                }
            }
            UiAction::OpenCloseWorkspaceModal => {
                if let Some(ws_id) = self.state.active_workspace_id {
                    self.open_close_modal_for_workspace(ws_id);
                } else {
                    self.show_toast("No active workspace to close", true);
                }
            }
            UiAction::PickerUp => {
                self.state.picker.move_up();
                self.request_redraw();
            }
            UiAction::PickerDown => {
                self.state.picker.move_down();
                self.request_redraw();
            }
            UiAction::PickerConfirm => self.confirm_replace_agent(),
            UiAction::PickerAdd => self.confirm_add_agent(),
            UiAction::PickerCancel => {
                self.state.picker.close();
                self.request_redraw();
            }
            UiAction::WorktreeCycle(direction) => {
                let capacity = self
                    .viewport_metrics()
                    .map_or(1, |metrics| self.worktree_list_layout(metrics).capacity);
                let modal = &mut self.state.worktree_modal;
                modal.advance_worktree(direction);
                modal.reveal_selected_checkout(capacity);
                self.request_redraw();
            }
            UiAction::WorktreeOpenExisting => self.open_existing_worktree(None),
            UiAction::WorktreeOpenCheckout(path) => self.open_existing_worktree(Some(path)),
            UiAction::WorktreeRefresh => {
                self.discover_worktrees();
                self.request_redraw();
            }
            UiAction::WorktreeModalText(text) => {
                if matches!(
                    self.state.worktree_modal.focus,
                    WorktreeControl::Branch | WorktreeControl::Base | WorktreeControl::Path
                ) {
                    self.state.worktree_modal.push_text(&text);
                    self.refresh_worktree_preview();
                }
                self.request_redraw();
            }
            UiAction::WorktreeTargetSetText(control, text) => {
                let modal = &mut self.state.worktree_modal;
                if !self.state.daemon_features.worktree_target || modal.submitting {
                    return;
                }
                match control {
                    WorktreeControl::Base => modal.base_input = text,
                    WorktreeControl::Path => modal.path_input = text,
                    _ => return,
                }
                self.refresh_worktree_preview();
                self.request_redraw();
            }
            UiAction::WorktreeModalSetText(text) => {
                self.state.worktree_modal.set_text(text);
                self.refresh_worktree_preview();
                self.request_redraw();
            }
            UiAction::WorktreeModalBackspace => {
                if matches!(
                    self.state.worktree_modal.focus,
                    WorktreeControl::Branch | WorktreeControl::Base | WorktreeControl::Path
                ) {
                    self.state.worktree_modal.pop_char();
                    self.refresh_worktree_preview();
                }
                self.request_redraw();
            }
            UiAction::WorktreeSelectBranch(intent) => {
                if self.state.worktree_modal.submitting {
                    return;
                }
                self.state.worktree_modal.intent = Some(intent);
                if self.state.daemon_features.worktree_target {
                    self.refresh_worktree_preview();
                }
                self.state.worktree_modal.focus = WorktreeControl::Intent;
                self.request_redraw();
            }
            UiAction::WorktreeCycleFocus(backwards) => {
                let modal = &self.state.worktree_modal;
                let checkouts_enabled = self.state.daemon_features.worktree_discovery
                    && self.state.connection == ConnectionState::Connected
                    && !modal.submitting
                    && (!modal.worktrees.is_empty() || modal.discovery_error.is_some());
                let create_enabled = self.state.can_create_worktree();
                let capacity = self
                    .viewport_metrics()
                    .map_or(1, |metrics| self.worktree_list_layout(metrics).capacity);
                let modal = &mut self.state.worktree_modal;
                modal.cycle_focus(
                    backwards,
                    self.state.daemon_features.worktree_target,
                    checkouts_enabled,
                    create_enabled,
                );
                if modal.focus == WorktreeControl::Checkouts {
                    modal.reveal_selected_checkout(capacity);
                }
                self.request_redraw();
            }
            UiAction::WorktreeFocus(control) => {
                self.state.worktree_modal.focus = control;
                self.request_redraw();
            }
            UiAction::WorktreeFocusCheckout(path) => {
                let modal = &mut self.state.worktree_modal;
                if let Some(index) = modal
                    .worktrees
                    .iter()
                    .position(|checkout| checkout.path == path)
                {
                    modal.worktree_index = index;
                    modal.focus = WorktreeControl::Checkouts;
                    self.request_redraw();
                }
            }
            UiAction::WorktreeActivateFocus => self.activate_worktree_focus(),
            UiAction::WorktreeMoveBranch(direction) => {
                let modal = &mut self.state.worktree_modal;
                if modal.focus == WorktreeControl::Intent {
                    let intent = daedalus_ui::state::WorktreeModalState::BRANCH_INTENTS
                        [usize::from(direction > 0)];
                    self.handle_dialog_action(UiAction::WorktreeSelectBranch(intent));
                }
            }
            UiAction::WorktreeModalConfirm => self.submit_worktree_modal(),
            UiAction::WorktreeModalCancel => {
                self.state.worktree_modal.close();
                self.request_redraw();
            }
            UiAction::CloseModalToggleCompose => {
                self.state.close_modal.toggle_compose();
                self.request_redraw();
            }
            UiAction::CloseModalToggleWorktree => {
                self.state.close_modal.toggle_worktree();
                self.request_redraw();
            }
            UiAction::CloseModalToggleForce => {
                self.state.close_modal.toggle_force();
                self.request_redraw();
            }
            UiAction::CloseModalToggleTeamWorktrees => {
                self.state.close_modal.toggle_team_worktrees();
                self.request_redraw();
            }
            UiAction::CloseModalMember(next) => {
                self.state.close_modal.change_member(next);
                self.request_redraw();
            }
            UiAction::CloseModalConfirm => self.confirm_close_workspace(),
            UiAction::CloseModalActivate => {
                let connected = self.state.connection == ConnectionState::Connected;
                if let Some(control) = self.state.close_modal.focused_control(connected) {
                    self.handle_dialog_action(control.action());
                }
            }
            UiAction::CloseModalCycleFocus(backwards) => {
                let connected = self.state.connection == ConnectionState::Connected;
                self.state.close_modal.cycle_focus(backwards, connected);
                self.request_redraw();
            }
            UiAction::CloseModalFocus(control) => {
                let connected = self.state.connection == ConnectionState::Connected;
                self.state.close_modal.focus_control(control, connected);
                self.request_redraw();
            }
            UiAction::CloseModalCancel => {
                if self.state.close_modal.submitting {
                    return;
                }
                self.state.close_modal.close();
                self.request_redraw();
            }
            _ => unreachable!("action routed to the wrong handler"),
        }
    }
}
