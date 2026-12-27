use super::{DaedalusApp, play_notification_ping};
use daedalus_proto::{PaneId, PaneRole, ServerEvent, WorkspaceId, WorkspaceInfo};
use daedalus_ui::{
    bridge::{PaneSelection, UiCommand, UiEvent},
    state::{ConnectionState, WorkspaceImageTab},
};

mod snapshot_recovery;
pub(crate) use snapshot_recovery::LiveSnapshotRetry;

/// What the prelude of `handle_daemon_event` records for its epilogue.
struct EventCtx {
    refresh_status_targets: bool,
    previous_workspace: Option<WorkspaceId>,
    search_generation: Option<u64>,
}

impl DaedalusApp {
    fn register_created_workspace(&mut self, workspace: WorkspaceInfo, select: bool) {
        let id = workspace.id;
        self.project_setups.absorb(std::slice::from_ref(&workspace));
        self.state.upsert_workspace(workspace);
        if select {
            self.state.select_workspace(id);
            self.state.close_search();
            self.schedule_resize_flush();
        }
    }

    fn on_daemon_connected(&mut self) {
        let previous = self.state.connection;
        if previous == ConnectionState::Reconnecting {
            let focused = self.state.focused_pane_id();
            self.state.workbench = None;
            self.state.restore_panel_focus(focused);
        }
        self.state.connection = ConnectionState::Connected;
        self.refresh_worktree_preview();
        if self.state.workspace_list_loaded {
            self.observe_inbox_alerts();
        }
        if previous != ConnectionState::Connected {
            self.run_pane_search();
            if self.state.active_overlay() == Some(daedalus_ui::state::ActiveOverlay::Settings)
                && self.state.settings.is_diagnostics_page()
                && self.state.settings.widget_workspace == self.state.active_workspace_id
            {
                self.refresh_diagnostics();
            }
        }
        if previous == ConnectionState::Reconnecting
            && self.state.settings.open
            && (self.state.settings.is_templates_page() || self.state.settings.is_custom_page())
            && let Some(id) = self.state.settings.widget_workspace
        {
            self.request_workbench(id, daedalus_proto::ClientMessage::ListWidgetTemplates);
        }
        if self.state.workspace_list_loaded {
            self.refresh_inactive_layout_saves();
            self.ensure_active_workspace_panes();
        }
        self.schedule_resize_flush();
    }

    fn on_daemon_disconnected(&mut self) {
        self.deferred_snapshot_needed.clear();
        self.live_snapshot_retries.clear();
        if let Some((workspace, ticket)) = self.state.daemon_disconnecting() {
            self.receive_agent_board(
                workspace,
                ticket,
                Err("Reconnect to refresh the board.".into()),
            );
        }
        if let Some(key) = &mut self.state.action_palette.inbox_password {
            // Keep consuming input until explicit dismissal. A delayed paste or
            // composition must never become a search query after a disconnect.
            key.0 = String::new();
            self.state.action_palette.inbox_sign_in_cancelled = true;
        }
        self.state.daemon_disconnected();
        if let Some(renderer) = &mut self.renderer {
            renderer.clear_inline_images();
        }
        self.cancel_find_anchor();
        self.anchored_scrollback_supported = false;
        self.pause_layout_saves();
        self.workbench_sync.seeding_workbench.clear();
        self.workbench_sync.watched_workbench = None;
        self.workbench_sync.widget_refresh_at = None;
        self.setup_disconnected();
        self.history.connection(false);
        self.interrupt_workspace_activity();
        self.action_feed.connection(false, None);
        self.diagnostics.disconnected();
        self.runner_failure_ticket = None;
        self.update_diagnostics_rows();
        self.resize_requests.clear();
        self.schedule_resize_flush();
    }

    pub(super) fn handle_daemon_event(&mut self, event: UiEvent) {
        self.observe_machine_event(&event);
        let ctx = self.before_daemon_event(&event);
        let refresh_tasks = matches!(
            &event,
            UiEvent::Connected
                | UiEvent::WorkspaceMembershipLoaded(_)
                | UiEvent::WorkspacesLoaded(_)
                | UiEvent::PaneClosed { .. }
                | UiEvent::PaneSpawned { .. }
        );
        match event {
            UiEvent::LocalPrompt(prompt) => self.on_local_prompt(prompt),
            UiEvent::ApplyPaneView {
                prompt,
                deadline,
                registration,
            } => {
                if registration.upgrade().is_some() {
                    if std::time::Instant::now() < deadline
                        && matches!(
                            prompt.request,
                            daedalus_proto::actions_v2::ActionRequest::PaneView { .. }
                                | daedalus_proto::actions_v2::ActionRequest::NotificationShow { .. }
                                | daedalus_proto::actions_v2::ActionRequest::FeedbackDraft { .. }
                        )
                    {
                        self.run_local_action(*prompt);
                    } else {
                        self.send_command(UiCommand::FinishLocalAction {
                            approval_id: prompt.approval_id,
                            outcome:
                                daedalus_proto::actions_v2::client_local::Completion::Cancelled,
                        });
                    }
                }
            }
            UiEvent::RunLocalAction(prompt) => self.run_local_action(*prompt),
            UiEvent::AgentBoardDetail {
                workspace_id,
                ticket,
                reply,
            } => {
                self.receive_agent_detail(workspace_id, ticket, *reply);
            }
            UiEvent::AgentTerminalTail {
                workspace_id,
                ticket,
                result,
            } => self.receive_agent_tail(workspace_id, ticket, result),
            UiEvent::AgentBoard {
                workspace_id,
                ticket,
                result,
            } => {
                if self.state.inbox.pending(workspace_id, ticket) {
                    self.state
                        .inbox
                        .receive_board(workspace_id, ticket, *result);
                    self.inbox_reply(workspace_id);
                } else {
                    self.receive_agent_board(workspace_id, ticket, *result);
                }
            }
            UiEvent::InboxCapability(trusted) => {
                self.state.inbox.reads.capability(trusted);
                self.state.inbox.refresh_at = None;
            }
            UiEvent::InboxReads {
                workspace_id,
                ticket,
                result,
            } => {
                let inbox = &mut self.state.inbox;
                let verified = inbox.reads.verified();
                let rejected =
                    matches!(result, Err(daedalus_ui::state::inbox::ReadError::Rejected));
                if inbox.reads.receive(workspace_id, ticket, result) {
                    if rejected || inbox.reads.verified() != verified {
                        inbox.opening = None;
                        inbox.pending_agent = None;
                    }
                    self.state.refresh_command_palette();
                    self.request_redraw();
                }
            }
            UiEvent::PinCapability(supported) => self.state.inbox.pins_supported = supported,
            UiEvent::AgentPlanCapability(supported) => self.on_agent_plan_capability(supported),
            UiEvent::AgentPlan {
                workspace_id,
                ticket,
                result,
            } => {
                if self.state.inbox.pending(workspace_id, ticket) {
                    self.state.inbox.receive_plan(workspace_id, ticket, *result);
                    self.inbox_reply(workspace_id);
                } else {
                    self.receive_agent_plan(workspace_id, ticket, *result);
                }
            }
            UiEvent::AgentTeam {
                workspace_id,
                ticket,
                result,
            } => self.receive_agent_team(workspace_id, ticket, *result),
            UiEvent::CloseGroupCapability(supported) => {
                self.state.daemon_features.close_group = supported
            }
            UiEvent::CloseGroupPreview { ticket, result } => {
                self.receive_close_group(ticket, result)
            }
            UiEvent::CloseWorkspaceTeam {
                workspace_id,
                ticket,
                team_running,
                worktrees,
            } => self.receive_close_workspace_team(workspace_id, ticket, team_running, *worktrees),
            UiEvent::WorkbenchCapability(supported) => {
                self.state.daemon_features.workbench = supported
            }
            UiEvent::Workbench {
                workspace_id,
                operation,
                response,
            } => self.workbench_response(workspace_id, operation, *response),
            UiEvent::ImagePreview {
                pane_id,
                token,
                result,
            } => self.on_image_preview(pane_id, token, result),
            UiEvent::ActionFeedCapability(supported, epoch) => {
                self.action_feed.connection(supported, epoch)
            }
            UiEvent::ActionFeedPage { token, result } => {
                if self.action_feed.received(token, result) {
                    self.update_diagnostics_rows();
                }
            }
            UiEvent::Diagnostics {
                workspace_id,
                ticket,
                result,
            } => {
                self.receive_diagnostics(workspace_id, ticket, *result);
            }
            UiEvent::PasteImageCapability(session) => {
                self.state.daemon_features.image_session = session
            }
            UiEvent::ImagePasted {
                session,
                pane_id,
                result,
            } => {
                if self.state.daemon_features.image_session == Some(session) {
                    match result {
                        Ok(()) => self.show_toast(
                            format!("PNG path pasted in terminal {}.", pane_id.short()),
                            false,
                        ),
                        Err(error) => self.show_toast(error, true),
                    }
                }
            }
            UiEvent::PlacePaneCapability(supported) => {
                self.state.task_views.place_supported = supported
            }
            UiEvent::MovePaneCapability(supported) => {
                self.state.task_views.move_supported = supported
            }
            UiEvent::RecordsCapability(supported) => {
                self.state.task_views.records_supported = supported
            }
            UiEvent::TerminalRecords {
                workspace_id,
                navigation,
                saved,
                result,
            } => {
                if self.state.active_workspace_id == Some(workspace_id)
                    && self.state.terminal_navigation() == navigation
                {
                    match result {
                        Err(error) => self.show_toast(error, true),
                        Ok(_) if saved => self.show_toast("Terminal records saved.", false),
                        Ok(records) if self.state.active_overlay().is_none() => {
                            self.open_records(records)
                        }
                        Ok(_) => {}
                    }
                }
            }
            UiEvent::TaskTreesCapability(supported) => {
                self.state.task_views.trees_supported = supported;
                if !supported {
                    self.state.task_views.trees.clear();
                }
            }
            UiEvent::TerminalTaskTrees {
                workspace_id,
                navigation,
                select,
                layout,
            } => self.receive_layout(workspace_id, navigation, select, Ok(layout)),
            UiEvent::TasksCapability(supported) => {
                if !supported {
                    self.state.task_views = Default::default();
                }
                self.state.task_views.supported = supported;
            }
            UiEvent::TerminalTasks {
                workspace_id,
                navigation,
                select,
                result,
            } => self.receive_tasks(workspace_id, navigation, select, result),
            UiEvent::TaskShell {
                workspace_id,
                navigation,
                task,
                result,
            } => self.receive_task_shell(workspace_id, navigation, task, result),
            UiEvent::AutomationCapability(connection) => {
                if self.state.daemon_features.automation != connection
                    && self.state.action_palette.is_automation()
                {
                    self.state.action_palette.close();
                }
                self.state.daemon_features.automation = connection;
            }
            UiEvent::Automation {
                workspace_id,
                session,
                connection,
                result,
            } => {
                if session == crate::inbox::RAIL_SESSION {
                    if self.state.daemon_features.automation == Some(connection) {
                        self.state.inbox.receive_helpers(
                            workspace_id,
                            result.map(|state| state.helpers).unwrap_or_default(),
                        );
                        if self.state.action_palette.inbox {
                            self.state.refresh_command_palette();
                        }
                        self.request_redraw();
                    }
                } else {
                    self.receive_automation(workspace_id, session, connection, result);
                }
            }
            UiEvent::RecoveryCapability(supported) => {
                self.state.daemon_features.recovery = supported
            }
            UiEvent::Recovery {
                workspace_id,
                session,
                result,
                notice,
            } => self.receive_recovery(workspace_id, session, result, notice),
            UiEvent::ChangesCapability(supported) => self.state.daemon_features.changes = supported,
            UiEvent::MachineCommitCapability(target) => {
                self.state.daemon_features.machine_commit = target;
            }
            UiEvent::CommitCapability(supported) => {
                self.state.daemon_features.commit_all = supported
            }
            UiEvent::FilesCapability(supported) => self.state.daemon_features.files = supported,
            UiEvent::FilesRead { ticket, result } => self.receive_files(ticket, result),
            UiEvent::JournalCapability(supported) => {
                self.history.connection(supported);
                self.state.daemon_features.workspace_activity = supported;
            }
            UiEvent::AnchoredScrollbackCapability(supported) => {
                self.anchored_scrollback_supported = supported;
            }
            UiEvent::TerminalResizeOwnershipCapability(supported) => {
                self.state.terminal_resize_ownership = supported;
            }
            UiEvent::TerminalResizeFinished {
                pane_id,
                ticket,
                outcome,
            } => {
                self.terminal_resize_finished(pane_id, ticket, outcome);
            }
            UiEvent::WorktreePreviewCapability(supported) => {
                self.state.daemon_features.worktree_preview = supported;
            }
            UiEvent::WorktreeTargetCapability(supported) => {
                self.state.daemon_features.worktree_target = supported;
            }
            UiEvent::WorktreePreview { ticket, result } => {
                self.state.worktree_modal.finish_preview(ticket, result);
            }
            UiEvent::WorktreeDiscoveryCapability(supported) => {
                self.state.daemon_features.worktree_discovery = supported;
            }
            UiEvent::WorktreesDiscovered { session, result } => {
                self.on_worktrees_discovered(session, result)
            }
            UiEvent::DaemonCapabilities {
                persistence_health,
                home_dir,
                project_setups,
                recent_projects,
                agent_board,
            } => {
                self.state.agent_board.supported = agent_board;
                self.state.persistence_health = persistence_health;
                self.daemon_home = home_dir;
                self.project_setups.set_daemon_backed(project_setups);
                if !recent_projects {
                    // Rows from the previous daemon would name folders this one never saw.
                    self.state.workspace_form.set_recent(Vec::new());
                }
            }
            UiEvent::RecentProjectsLoaded(projects) => {
                self.hide_open_recent_projects();
                self.state.workspace_form.set_recent(projects);
            }
            UiEvent::RecentProjectsFinished { session, result } => {
                if self
                    .state
                    .workspace_form
                    .finish_recent_refresh(session, result.is_err())
                    && let Ok(projects) = result
                {
                    self.hide_open_recent_projects();
                    self.state.workspace_form.set_recent(projects);
                }
            }
            UiEvent::ProjectSetupChanged {
                root_dir,
                assignments,
            } => {
                if self.state.daemon_features.workbench {
                    self.send_command(UiCommand::ReconcileWorkspaceMembership);
                } else {
                    self.project_setup_changed(&root_dir, assignments);
                }
            }
            UiEvent::ProjectSetupMigrationFinished {
                workspace_id,
                request_id,
                result,
            } => {
                if self
                    .project_setups
                    .finish_migration(workspace_id, request_id, result.is_ok())
                {
                    self.refresh_workspace_setup(workspace_id);
                    if let Err(message) = result {
                        self.show_toast(message, true);
                    }
                }
            }
            UiEvent::WorkspaceSettingsSaved {
                workspace_id,
                request_id,
                result,
            } => {
                self.workspace_settings_saved(workspace_id, request_id, result);
            }
            UiEvent::SettingsPresetsLaunched {
                workspace_id,
                request_id,
                result,
            } => {
                self.workspace_presets_launched(workspace_id, request_id, result);
            }
            UiEvent::RunnerFailureTrace {
                pane_id,
                ticket,
                result,
            } => {
                self.receive_runner_failure(pane_id, ticket, *result);
            }
            UiEvent::ActivityRead { token, page } => self.on_activity_read(token, page),
            UiEvent::ActivityReadFailed(token) => self.history.failed(token),
            UiEvent::WorkspaceActivityRead {
                workspace_id,
                ticket,
                result,
            } => {
                self.receive_workspace_activity(workspace_id, ticket, result);
            }
            UiEvent::CustomTerminalLaunchFinished { ticket, result } => {
                self.state.settings.finish_terminal_launch(ticket, result);
            }
            UiEvent::Connected => self.on_daemon_connected(),
            UiEvent::Disconnected => self.on_daemon_disconnected(),
            UiEvent::WorkspaceCloseFinished(id) => {
                if self.state.close_modal.workspace_id == Some(id) {
                    if self.state.close_modal.group.is_some() && self.state.close_modal.submitting {
                        self.state.close_modal.close();
                    } else {
                        self.state.close_modal.submitting = false;
                    }
                }
            }
            UiEvent::WorkspacesLoaded(workspaces) => self.load_workspaces(workspaces),
            UiEvent::WorkspaceMembershipLoaded(workspaces)
            | UiEvent::WorkspaceCloseFailed(workspaces) => {
                self.refresh_workspace_membership(workspaces);
            }
            UiEvent::SetupInspected { session, result } => self.setup_inspected(session, result),
            UiEvent::SetupInstallerStarted {
                workspace_id,
                pane_id,
            } => self.setup_installer_started(workspace_id, pane_id),
            UiEvent::SetupInstallerFinished(pane, code) => {
                self.setup_installer_finished(pane, code)
            }
            UiEvent::SetupInstallerFailed {
                workspace_id,
                message,
            } => self.setup_failed(workspace_id, message),
            UiEvent::SetupApplied {
                workspace_id,
                error,
            } => self.setup_applied(workspace_id, error),
            UiEvent::WorktreeSubmission { session, result } => {
                self.on_worktree_submission(session, result)
            }
            UiEvent::WorkspaceOnlyResult { session, result } => {
                let error = result.as_ref().err().cloned();
                let current = self.state.workspace_form.finish_submission(session, error);
                if let Ok(workspace) = result {
                    self.register_created_workspace(workspace, current);
                }
            }
            UiEvent::ManualWorkspaceCreated { session, workspace } => {
                self.setup_created(session, workspace);
            }
            UiEvent::ManualWorkspaceFailed { session, message } => {
                self.setup_creation_failed(session, message)
            }
            UiEvent::WorkspaceCreated(ws) => self.register_created_workspace(ws, true),
            UiEvent::WorkspacePanesEnsured {
                workspace_id,
                complete,
            } => {
                self.state.finish_workspace_spawning(workspace_id, complete);
            }
            UiEvent::PaneSpawned {
                summary,
                select_tab,
            } => self.on_pane_spawned(summary, select_tab),
            UiEvent::AssignmentStarted {
                workspace_id,
                pane_id,
                assignment,
                navigation,
            } => self.assignment_started(workspace_id, pane_id, assignment, navigation),
            UiEvent::TerminalCloseFailed {
                pane_id,
                session,
                message,
            } => {
                self.state
                    .terminal_close_modal
                    .fail_submission(pane_id, session, message);
            }
            UiEvent::WorkspaceStopFailed {
                workspace_id,
                session,
                message,
            } => {
                self.state
                    .stop_workspace_modal
                    .fail_submission(workspace_id, session, message);
            }
            UiEvent::PaneClosed { pane_id } => self.on_pane_closed(pane_id),
            UiEvent::Snapshot(snapshot) => {
                let pane_id = snapshot.pane_id;
                if let Some(pane_id) = self.state.apply_grid_snapshot(snapshot) {
                    self.request_recovery_snapshot(pane_id);
                } else {
                    self.deferred_snapshot_needed.remove(&pane_id);
                    self.workspace_activity_snapshot_finished(pane_id, true);
                    self.request_scrollback_if_needed(pane_id);
                }
            }
            UiEvent::RecoveredSnapshot { pane_id, snapshot } => {
                self.apply_recovered_snapshot(pane_id, snapshot);
            }
            UiEvent::DeferredSnapshot {
                pane_id,
                snapshot,
                retry_on_visible,
            } => self.apply_deferred_snapshot(pane_id, snapshot, retry_on_visible),
            UiEvent::ScrollbackLoaded {
                pane_id,
                generation,
                total_scrollback,
                page,
                rows,
            } => {
                if self
                    .state
                    .panes
                    .get(&pane_id)
                    .and_then(|pane| pane.copy_ticket())
                    == Some(generation)
                {
                    self.complete_copy_page(pane_id, rows);
                } else if let Some(pane) = self.state.panes.get_mut(&pane_id) {
                    pane.apply_scrollback(generation, total_scrollback, rows, page);
                }
            }
            UiEvent::ScrollbackFailed {
                pane_id,
                generation,
                message,
            } => {
                let visible = self.state.position_of(pane_id).is_some();
                if self
                    .state
                    .panes
                    .get(&pane_id)
                    .and_then(|pane| pane.copy_ticket())
                    == Some(generation)
                {
                    self.complete_copy_page(pane_id, Vec::new());
                } else if let Some(pane) = self.state.panes.get_mut(&pane_id)
                    && pane.fail_scrollback(generation)
                    && visible
                {
                    self.show_toast(message, true);
                }
            }
            UiEvent::ScrollbackAt {
                pane_id,
                ticket,
                result,
            } => {
                if let Some(pane) = self.state.panes.get(&pane_id)
                    && pane.copy_ticket() == Some(ticket)
                {
                    let rows = result
                        .ok()
                        .filter(|page| page.history_generation == pane.history_generation())
                        .map(|page| page.rows)
                        .unwrap_or_default();
                    self.complete_copy_page(pane_id, rows);
                } else if self.is_workspace_activity_reply(pane_id, ticket) {
                    self.complete_workspace_activity_anchor(result);
                } else {
                    self.complete_find_anchor(pane_id, ticket, result);
                }
            }
            UiEvent::SearchFailed {
                pane_id,
                generation,
                message,
            } => {
                if let Some(search) = self.state.search.as_mut()
                    && search.pane_id == pane_id
                    && search.generation == generation
                {
                    search.error = Some(message);
                }
            }
            UiEvent::SearchResults {
                pane_id,
                generation,
                total_scrollback,
                matches,
            } => {
                if self
                    .state
                    .apply_search_results(pane_id, generation, total_scrollback, matches)
                {
                    self.scroll_to_active_search_match();
                }
            }
            UiEvent::AgentStateChanged {
                workspace_id,
                pane_id,
                state,
            } => {
                // The membership update carries both signals. Wait for it before
                // alerting so inference cannot race a simultaneous OSC report.
                self.state.apply_agent_state(workspace_id, pane_id, state);
            }
            UiEvent::WorkspaceRuntimeUpdated {
                workspace_id,
                bound_ports,
                containers,
                git_status,
                git_branch,
            } => {
                self.state.apply_workspace_runtime(
                    workspace_id,
                    bound_ports,
                    containers,
                    git_status,
                    git_branch,
                );
            }
            UiEvent::ServerEvent(ServerEvent::WorkbenchChanged { workspace_id, .. }) => {
                self.request_workbench(
                    workspace_id,
                    daedalus_proto::ClientMessage::GetWorkbench { workspace_id },
                );
            }
            UiEvent::ServerEvent(server_event) => self.apply_terminal_event(server_event),
            UiEvent::UnsentCommands => {
                // Preserve the last command's outcome, especially a committed
                // close whose membership refresh lost the connection.
                let notice = "Connection lost. Pending commands were not sent.";
                let message = match &self.state.toast.current {
                    Some((previous, true, _)) if previous.ends_with(notice) => previous.clone(),
                    Some((previous, true, _)) => format!("{previous} {notice}"),
                    _ => notice.to_owned(),
                };
                self.state.show_toast(message, true);
            }
            UiEvent::Toast { message, is_error } => {
                self.state.show_toast(message, is_error);
            }
        }

        if refresh_tasks {
            self.refresh_tasks();
        }
        self.after_daemon_event(ctx);
        self.resolve_machine_target();
    }

    fn before_daemon_event(&mut self, event: &UiEvent) -> EventCtx {
        let refresh_status_targets =
            !matches!(event, UiEvent::ServerEvent(ServerEvent::GridDelta(_)));
        let previous_workspace = self.state.active_workspace_id;
        let search_generation = self.state.search.as_ref().map(|search| search.generation);
        self.state
            .recap
            .observe(event, &self.state.workspaces, &self.state.panes);
        if let Some(id) = self.history_workspace_for_event(event) {
            self.history.changed(id);
            if self.state.action_palette.inbox
                && matches!(
                    event,
                    UiEvent::AgentStateChanged { .. }
                        | UiEvent::ServerEvent(ServerEvent::PaneExited { .. })
                )
                && !self.state.inbox.queue.contains(&id)
            {
                self.state.inbox.queue.push_back(id);
            }
        }
        self.sync_history_visit();
        EventCtx {
            refresh_status_targets,
            previous_workspace,
            search_generation,
        }
    }

    fn after_daemon_event(&mut self, ctx: EventCtx) {
        if let Some(search) = &self.state.search
            && Some(search.generation) != ctx.search_generation
        {
            self.run_pane_search();
        }
        self.state.recap.select(self.state.active_workspace_id);
        self.close_stale_files();
        self.state.refresh_stop_workspace_modal();
        if ctx.previous_workspace != self.state.active_workspace_id {
            self.cancel_divider_drag();
            self.prepare_active_workbench_layout();
            self.sync_bridge_workspace();
            self.state.clear_divider_focus();
            self.reveal_active_workspace();
        }
        if ctx.refresh_status_targets {
            self.state.refresh_command_palette();
            if self.state.settings.open {
                self.sync_status_targets();
            }
        }
        self.pointer.retire_selection_gestures(&self.state);
        self.advance_workspace_activity_anchor();
        self.flush_due_resizes(false);
        self.request_redraw();
    }

    fn on_local_prompt(
        &mut self,
        prompt: Option<Box<daedalus_proto::actions_v2::client_local::Prompt>>,
    ) {
        self.state.local_prompt.replace(prompt);
    }

    fn on_agent_plan_capability(&mut self, supported: bool) {
        let panel = &mut self.state.agent_board;
        panel.plans_supported = supported;
        if !supported {
            panel.plans = Default::default();
            panel.suspended_goal = None;
            if let Some(editor) = &mut panel.editor {
                if editor.kind.is_plan() {
                    panel.editor = None;
                    panel.focused = None;
                } else {
                    editor.goal_parent = None;
                }
            }
            self.state.sync_agent_board_attention_focus();
        }
    }

    fn on_image_preview(
        &mut self,
        pane_id: PaneId,
        token: uuid::Uuid,
        result: Result<daedalus_proto::rpc::ImagePreview, String>,
    ) {
        if self
            .state
            .image_preview
            .pending
            .as_ref()
            .is_some_and(|(pane, request, _)| (*pane, *request) == (pane_id, token))
        {
            let (_, _, path) = self.state.image_preview.pending.take().unwrap();
            if self.state.focused_pane_id() == Some(pane_id)
                && let Some(workspace) = self.state.active_workspace_id
            {
                match result {
                    Ok(image) if image.valid() => {
                        self.state.close_search();
                        self.state.image_preview.current = Some(WorkspaceImageTab {
                            id: token,
                            workspace,
                            path,
                            image,
                            selected: true,
                        });
                    }
                    Ok(_) => self.show_toast("Invalid preview received.", true),
                    Err(error) => self.show_toast(error, true),
                }
            }
        }
    }

    fn on_worktrees_discovered(
        &mut self,
        session: u64,
        result: Result<Vec<daedalus_proto::GitWorktreeInfo>, String>,
    ) {
        let modal = &mut self.state.worktree_modal;
        if modal.open && modal.session() == session {
            modal.discovery_pending = false;
            modal.reset_checkouts();
            match result {
                Ok(worktrees) => {
                    modal.worktrees = worktrees;
                    modal.discovery_error = None;
                }
                Err(error) => modal.discovery_error = Some(error),
            }
        }
    }

    fn on_activity_read(&mut self, token: u64, page: daedalus_proto::ActivityPage) {
        use daedalus_ui::activity_history::PageUpdate;
        let update = self.history.received(token, &page);
        if self.state.daemon_features.workspace_activity
            && self
                .state
                .workspaces
                .iter()
                .any(|workspace| workspace.id == page.workspace_id)
        {
            self.workspace_activity
                .observe(page.workspace_id, page.cursor);
        }
        match update {
            Some(PageUpdate::Recap { first, gap }) => {
                self.state
                    .recap
                    .journal(&page, first, gap, &self.state.panes)
            }
            Some(PageUpdate::Foreground(count)) => self
                .state
                .recap
                .foreground_activity(page.workspace_id, count),
            None => {}
        }
    }

    fn on_worktree_submission(&mut self, session: u64, result: Result<WorkspaceInfo, String>) {
        let error = result.as_ref().err().cloned();
        let current = self.state.worktree_modal.finish_submission(session, error);
        if current
            && (self.state.daemon_features.worktree_preview
                || self.state.daemon_features.worktree_target)
            && let Err(message) = &result
        {
            self.show_toast(message.clone(), true);
            self.state.worktree_modal.invalidate_preview();
            self.refresh_worktree_preview();
        }
        if let Ok(workspace) = result {
            let message = current.then(|| {
                if workspace.root_dir.as_os_str().is_empty() {
                    "Worktree opened.".into()
                } else {
                    format!("Worktree opened · {}", workspace.root_dir.display())
                }
            });
            self.register_created_workspace(workspace, current);
            if let Some(message) = message {
                self.show_toast(message, false);
            }
        }
    }

    fn on_pane_spawned(&mut self, summary: daedalus_proto::PaneSummary, select_tab: PaneSelection) {
        match select_tab {
            PaneSelection::Unspecified => self.state.register_pane(summary, false),
            PaneSelection::Select => self.state.register_pane(summary, true),
            PaneSelection::IfCurrent(navigation)
                if self
                    .state
                    .launch_selection_is_current(summary.workspace_id, navigation) =>
            {
                let (workspace, role, pane) = (summary.workspace_id, summary.role, summary.id);
                self.state.register_pane(summary, false);
                self.state
                    .select_session_automatically(workspace, role, pane);
            }
            PaneSelection::Preserve | PaneSelection::IfCurrent(_) => {
                self.state.register_pane_preserving_tab(summary);
            }
        }
        self.observe_inbox_alerts();
        self.schedule_resize_flush();
    }

    fn on_pane_closed(&mut self, pane_id: PaneId) {
        self.resize_requests.remove(&pane_id);
        self.deferred_snapshot_needed.remove(&pane_id);
        self.live_snapshot_retries.remove(&pane_id);
        self.setup_installer_finished(pane_id, None);
        self.state.remove_session(pane_id);
        self.observe_inbox_alerts();
        if let Some(daedalus_ui::agent_board::Action::Attention(target)) =
            &self.state.agent_board.focused
            && target.resolve(&self.state).is_none()
        {
            self.state.agent_board.focused = Some(self.state.agent_board.region_focus());
        }
        self.schedule_resize_flush();
    }

    /// Takes in the full workspace list the daemon sends on connect.
    fn load_workspaces(&mut self, workspaces: Vec<WorkspaceInfo>) {
        self.absorb_workspaces(workspaces);
        self.refresh_inactive_layout_saves();
        self.offer_first_workspace();
        self.ensure_active_workspace_panes();
        self.schedule_resize_flush();
    }

    /// Takes in a later workspace list and recovers panes this client has not seen yet.
    fn refresh_workspace_membership(&mut self, workspaces: Vec<WorkspaceInfo>) {
        let previously_active = self.state.active_workspace_id;
        let new_panes: Vec<PaneId> = workspaces
            .iter()
            .flat_map(|workspace| &workspace.panes)
            .filter_map(|pane| (!self.state.panes.contains_key(&pane.id)).then_some(pane.id))
            .collect();
        self.absorb_workspaces(workspaces);
        if self.state.active_workspace_id != previously_active {
            self.ensure_active_workspace_panes();
        }
        for pane_id in new_panes {
            self.request_recovery_snapshot(pane_id);
        }
        self.schedule_resize_flush();
    }

    fn absorb_workspaces(&mut self, workspaces: Vec<WorkspaceInfo>) {
        self.project_setups.absorb(&workspaces);
        for migration in self.project_setups.migrations(&workspaces) {
            self.send_setup_migration(migration);
        }
        self.restore_session_names(&workspaces);
        let previous_navigation = self.state.terminal_navigation();
        self.state.set_workspaces(workspaces);
        for ws in &self.state.workspaces {
            self.state
                .titles
                .entry(ws.id)
                .or_insert_with(|| self.preferences.workspace(ws.id).titles);
        }
        self.observe_inbox_alerts();
        self.resize_requests
            .retain(|pane_id, _| self.state.panes.contains_key(pane_id));
        self.deferred_snapshot_needed
            .retain(|pane_id| self.state.panes.contains_key(pane_id));
        self.retire_inactive_snapshot_retries();
        self.prune_layout_saves();
        self.reconcile_setup_installer(previous_navigation);
    }

    fn agent_output_pane(&self, event: &ServerEvent) -> Option<PaneId> {
        match event {
            ServerEvent::GridDelta(delta)
                if !delta.dirty_rows.is_empty()
                    && self
                        .state
                        .panes
                        .get(&delta.pane_id)
                        .is_some_and(|pane| pane.summary.role == PaneRole::Agent) =>
            {
                Some(delta.pane_id)
            }
            ServerEvent::ResyncRequired { pane_id } => Some(*pane_id),
            _ => None,
        }
    }

    fn history_workspace_for_event(&self, event: &UiEvent) -> Option<WorkspaceId> {
        match event {
            UiEvent::AgentStateChanged { workspace_id, .. }
            | UiEvent::WorkspaceRuntimeUpdated { workspace_id, .. }
            | UiEvent::ServerEvent(ServerEvent::ExternalStatusUpdated { workspace_id, .. }) => {
                Some(*workspace_id)
            }
            UiEvent::ServerEvent(event) => {
                let pane_id = match event {
                    ServerEvent::CommandFinished { pane_id, .. }
                    | ServerEvent::PaneExited { pane_id, .. } => Some(*pane_id),
                    _ => self.agent_output_pane(event),
                }?;
                self.state
                    .panes
                    .get(&pane_id)
                    .map(|pane| pane.summary.workspace_id)
            }
            _ => None,
        }
    }

    fn apply_terminal_event(&mut self, server_event: ServerEvent) {
        let ended = match &server_event {
            ServerEvent::PaneExited { pane_id, exit_code } => Some((*pane_id, *exit_code)),
            _ => None,
        };
        let changed_pane = self.agent_output_pane(&server_event);
        let watch_attention = match &server_event {
            ServerEvent::GridDelta(delta)
                if self.ui_config.notification_ping
                    && self
                        .state
                        .panes
                        .get(&delta.pane_id)
                        .is_some_and(|p| !p.unread_attention) =>
            {
                Some(delta.pane_id)
            }
            _ => None,
        };
        if let Some(resync_pane_id) = self.state.apply_server_event(server_event) {
            self.request_recovery_snapshot(resync_pane_id);
        }
        self.sync_history_visit();
        if let Some(id) = watch_attention
            && self
                .state
                .panes
                .get(&id)
                .is_some_and(|p| p.unread_attention)
            && let Some(window) = &self.window
        {
            play_notification_ping(self.ui_config.personalization.sound);
            window.request_user_attention(Some(winit::window::UserAttentionType::Informational));
        }
        if let Some((id, code)) = ended {
            self.observe_inbox_alerts();
            self.setup_installer_finished(id, code);
        }
        if let Some(pane_id) = changed_pane {
            self.request_scrollback_if_needed(pane_id);
        }
    }
}
