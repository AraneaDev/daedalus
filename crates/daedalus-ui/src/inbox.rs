//! Controller for the searchable inbox. Use the existing Board transport, with
//! independent tickets and at most two workspaces being read at once.
mod reads;
use super::DaedalusApp;
use daedalus_proto::{WorkspaceId, actions_v2::ActionRequest, agent_bus::Request};
use daedalus_ui::{
    agent_board::WorkspaceScope,
    bridge::{AgentBoardCheck, TaskSelection, UiCommand},
    state::{
        ConnectionState, GlobalCommand,
        inbox::{AgentJump, Destination, InboxPane, InboxStatus, PendingAgent, Target},
    },
};
use std::time::{Duration, Instant};
use uuid::Uuid;

// Palette sessions start at 1. Keep background helper reads separate from
// the interactive Automation dialog, even if it is opened during a read.
pub(crate) const RAIL_SESSION: u64 = 0;

impl DaedalusApp {
    pub(crate) fn open_inbox(&mut self) {
        self.sync_machine_inbox();
        self.pointer.painted_inbox.clear();
        self.state.open_action_palette();
        let palette = &mut self.state.action_palette;
        palette.global = true;
        palette.inbox = true;
        palette.query = self.state.inbox.query.clone();
        self.state.inbox.notice = None;
        self.state.inbox.opening = None;
        self.state.inbox.refresh_at = None;
        self.state.refresh_command_palette();
        if let Some(command) = self
            .state
            .inbox
            .selection
            .as_ref()
            .and_then(|target| self.state.inbox.command(target))
        {
            self.state.action_palette.select_global(&command);
        }
        self.poll_inbox(Instant::now());
        self.request_redraw();
    }

    pub(crate) fn poll_inbox(&mut self, now: Instant) {
        self.poll_reads(self.state.inbox.refresh_at.is_none_or(|due| due <= now));
        let inbox = &mut self.state.inbox;
        let full = self.state.action_palette.inbox;
        if !full {
            inbox.opening = None;
        }
        if self.state.connection != ConnectionState::Connected || !self.state.agent_board.supported
        {
            if self.state.connection != ConnectionState::Connected {
                inbox.refresh_at = None;
            } else if inbox.refresh_at.is_none_or(|due| due <= now) {
                inbox.refresh_at = Some(now + Duration::from_secs(5));
            }
            inbox.queue.clear();
            inbox.opening = None;
            return;
        }
        inbox.retain(&self.state.workspaces);
        // Opening the inbox during a background pass requires a fresh read
        // with plans. Periodic passes must let pending activations finish.
        let opening = full && inbox.refresh_at.is_none();
        if inbox.refresh_at.is_none_or(|due| due <= now) {
            for ws in &self.state.workspaces {
                let visible = full
                    || ws.panes.iter().any(|id| {
                        self.state.panes.get(id).is_some_and(|view| {
                            view.summary.workspace_id == ws.id
                                && InboxStatus::from_summary(&view.summary).is_some()
                        })
                    });
                if visible && (opening || !inbox.busy(ws.id)) && !inbox.queue.contains(&ws.id) {
                    inbox.queue.push_back(ws.id);
                }
            }
            inbox.refresh_at = Some(now + Duration::from_secs(5));
        }
        while self.state.inbox.loading() < 2 {
            let Some(id) = self.state.inbox.queue.pop_front() else {
                break;
            };
            if self.state.inbox.busy(id) {
                self.state.inbox.queue.push_front(id);
                break;
            }
            self.read_inbox(id);
        }
    }

    fn read_inbox(&mut self, workspace_id: WorkspaceId) {
        let plans = self.state.action_palette.inbox && self.state.agent_board.plans_supported;
        let saved = self.preferences.workspace(workspace_id);
        let ticket = self.state.inbox.begin(workspace_id, plans);
        self.state
            .inbox
            .restore_dismissed_asks(workspace_id, saved.dismissed_asks);
        if let Some(connection) = self.state.daemon_features.automation {
            self.send_command(UiCommand::Automation {
                request: Box::new(ActionRequest::AutomationStatus { workspace_id }),
                session: RAIL_SESSION,
                connection,
            });
        }
        let scope = WorkspaceScope::default();
        if !self.send_command(UiCommand::AgentBoard {
            workspace_id,
            ticket,
            request: Request::Board,
            check: AgentBoardCheck {
                inbox_after: Some(
                    self.state
                        .inbox
                        .panel(workspace_id)
                        .and_then(|panel| panel.snapshot.as_ref())
                        .and_then(|board| board.recent.last())
                        .map_or(0, |event| event.sequence),
                ),
                ..Default::default()
            },
            scope: scope.clone(),
        }) {
            self.state
                .inbox
                .receive_board(workspace_id, ticket, Err("Board unavailable".into()));
        }
        if plans
            && !self.send_command(UiCommand::AgentPlan {
                ticket,
                request: ActionRequest::AgentPlanGet { workspace_id },
                scope,
            })
        {
            self.state
                .inbox
                .receive_plan(workspace_id, ticket, Err("Plans unavailable".into()));
        }
        if !self.state.inbox.busy(workspace_id) {
            self.inbox_reply(workspace_id);
        }
    }

    pub(crate) fn inbox_reply(&mut self, id: WorkspaceId) {
        if !self.state.action_palette.inbox {
            self.request_redraw();
            return;
        }
        if self.state.inbox.busy(id) || self.state.inbox.queue.contains(&id) {
            return;
        }
        self.state.refresh_command_palette();
        if self
            .state
            .inbox
            .opening
            .as_ref()
            .is_some_and(|target| target.workspace == id)
        {
            let target = self.state.inbox.opening.take().unwrap();
            if self.state.inbox.command(&target).is_some() {
                self.open_inbox_decision(target);
            } else {
                self.state.inbox.notice = Some("Board item is no longer available");
            }
        }
        self.request_redraw();
    }

    fn selected_inbox_target(&self) -> Option<Target> {
        let palette = &self.state.action_palette;
        if palette.inbox_selection_removed {
            return None;
        }
        let GlobalCommand::InboxRow(key) = palette.commands.get(palette.selected_index)? else {
            return None;
        };
        self.state.inbox.target(*key)
    }

    pub(crate) fn inbox_shortcut(&mut self, pin: bool) {
        let Some(target) = self.selected_inbox_target() else {
            return;
        };
        match target.destination {
            Destination::Agent(ref agent) if pin && self.state.can_pin_inbox_pane(agent) => {
                self.send_command(UiCommand::SetPinned {
                    workspace_id: agent.workspace,
                    pane_id: agent.pane,
                    pinned: !self.state.panes[&agent.pane].summary.pinned,
                });
            }
            Destination::Agent(ref agent) if !pin => {
                self.state.read_inbox_pane(agent);
                self.state.refresh_command_palette();
                self.state.action_palette.inbox_selection_removed = false;
                self.request_redraw();
            }
            Destination::Completion(key) if !pin => {
                self.state.inbox.mark_read(target.workspace, key);
                self.state.refresh_command_palette();
                self.state.action_palette.inbox_selection_removed = false;
                self.request_redraw();
            }
            _ => {}
        }
    }

    pub(crate) fn open_inbox_terminal(&mut self, agent: &InboxPane) -> bool {
        self.state.inbox.pending_agent = None;
        let workspace_id = agent.workspace;
        if !self.state.current_inbox_pane(agent) {
            return false;
        }
        // An inactive workspace could have been reorganized since our last visit.
        if self.state.inbox_needs_tasks(workspace_id)
            || (self.state.task_views.supported
                && self.state.active_workspace_id != Some(workspace_id))
        {
            let ticket = Uuid::new_v4();
            let request = if self.state.task_views.trees_supported {
                ActionRequest::TerminalTaskTrees { workspace_id }
            } else {
                ActionRequest::TerminalTasks { workspace_id }
            };
            if !self.send_command(UiCommand::TerminalTasks {
                request: Box::new(request),
                navigation: self.state.terminal_navigation(),
                select: Some(TaskSelection::Inbox(ticket)),
            }) {
                return false;
            }
            let palette = &self.state.action_palette;
            self.state.inbox.pending_agent = Some(PendingAgent {
                ticket,
                target: agent.clone(),
                palette: palette.inbox.then(|| palette.session()),
            });
            return true;
        }
        self.focus_inbox_terminal(agent)
    }

    pub(super) fn finish_inbox_jump(
        &mut self,
        ticket: Uuid,
        navigation: u64,
        workspace: WorkspaceId,
        verified: bool,
    ) {
        let pending = &mut self.state.inbox.pending_agent;
        if pending.as_ref().is_none_or(|item| item.ticket != ticket) {
            return;
        }
        let item = pending.take().unwrap();
        let palette = &self.state.action_palette;
        if item.target.workspace != workspace
            || navigation != self.state.terminal_navigation()
            || item.palette != palette.inbox.then(|| palette.session())
            || (!palette.inbox && self.state.active_overlay().is_some())
        {
            return;
        }
        if !verified || !self.focus_inbox_terminal(&item.target) {
            if self.state.action_palette.inbox {
                self.state.inbox.notice = Some("Agent is no longer available");
                self.request_redraw();
            } else {
                self.show_toast("Agent is no longer available", true);
            }
        }
    }

    fn focus_inbox_terminal(&mut self, agent: &InboxPane) -> bool {
        if !self.state.open_inbox_pane(agent) {
            return false;
        }
        self.state.action_palette.close();
        self.state.inbox.return_from = None;
        self.sync_agent_board_workspace();
        self.sync_bridge_workspace();
        self.prepare_active_workbench_layout();
        self.reveal_active_workspace();
        self.schedule_resize_flush();
        self.request_redraw();
        true
    }

    pub(crate) fn jump_agent(&mut self, jump: AgentJump) {
        self.state.inbox.pending_agent = None;
        if !self.state.action_palette.inbox {
            self.sync_machine_inbox();
            self.state.rebuild_inbox();
        }
        let Some(target) = self.state.agent_jump_target(jump) else {
            if self.state.action_palette.inbox {
                self.state.inbox.notice = Some("No matching agent at that position");
                self.request_redraw();
            } else {
                self.show_toast("No matching agent at that position", false);
            }
            return;
        };
        self.state.inbox.opening = None;
        self.state.inbox.selection = Some(target.clone());
        match target.destination {
            Destination::Agent(agent) => {
                if !self.open_inbox_terminal(&agent) {
                    self.show_toast("Agent is no longer available", true);
                }
            }
            Destination::Machine(remote) => {
                let query = self.state.inbox.query.clone();
                self.choose_machine_result(remote);
                self.state.inbox.query = query;
            }
            _ => unreachable!("agent jumps only select terminals"),
        }
    }

    pub(crate) fn open_inbox_row(&mut self, key: Uuid) {
        if !self.state.action_palette.inbox || self.state.action_palette.inbox_password.is_some() {
            return;
        }
        self.state.inbox.notice = None;
        self.state.inbox.opening = None;
        self.state.inbox.pending_agent = None;
        if let Some(target) = self.state.inbox.target(key) {
            self.state.inbox.query = self.state.action_palette.query.clone();
            self.state.inbox.selection = Some(target.clone());
            match &target.destination {
                Destination::Machine(item) => {
                    self.choose_machine_result(*item);
                    return;
                }
                Destination::Stale(_) => return,
                Destination::Agent(agent) => {
                    if self.open_inbox_terminal(agent) {
                        return;
                    }
                }
                _ if self.state.agent_board.supported
                    && self
                        .state
                        .workspaces
                        .iter()
                        .any(|ws| ws.id == target.workspace) =>
                {
                    // A read already in flight could predate the click. Queue a
                    // fresh one behind it before revealing any review controls.
                    self.state.inbox.queue.retain(|id| *id != target.workspace);
                    self.state.inbox.queue.push_front(target.workspace);
                    if !matches!(target.destination, Destination::Unavailable) {
                        self.state.inbox.opening = Some(target);
                    }
                    self.poll_inbox(Instant::now());
                    self.request_redraw();
                    return;
                }
                _ => {}
            }
        }
        self.state.refresh_command_palette();
        self.state.inbox.notice = Some("Agent is no longer available");
        self.request_redraw();
    }
}
