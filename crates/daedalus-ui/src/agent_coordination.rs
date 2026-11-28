use super::{DaedalusApp, ViewportMetrics};
use daedalus_proto::WorkspaceId;
use daedalus_proto::agent_bus::{Board, Request};
use daedalus_ui::agent_board::{self, Action, Tab};
use daedalus_ui::bridge::UiCommand;
use daedalus_ui::layout::HitTarget;
use daedalus_ui::state::ConnectionState;
use std::time::{Duration, Instant};
use uuid::Uuid;
use winit::keyboard::{Key, NamedKey};

impl DaedalusApp {
    pub(super) fn open_agent_board(&mut self) {
        let panel = &mut self.state.agent_board;
        panel.visible = Some(true);
        panel.tab = Tab::Tasks;
        panel.focused = Some(Action::Toggle);
        self.schedule_resize_flush();
        self.request_redraw();
    }

    pub(super) fn poll_agent_board(&mut self, now: Instant) {
        let id = self.state.active_workspace_id;
        let panel = &mut self.state.agent_board;
        if panel.workspace != id {
            let initial = panel.workspace.is_none();
            *panel = agent_board::AgentBoard {
                workspace: id,
                supported: panel.supported,
                visible: if initial { panel.visible } else { None },
                focused: if initial { panel.focused.take() } else { None },
                ..Default::default()
            };
        }
        if self.state.connection == ConnectionState::Connected
            && self.state.agent_board.supported
            && agent_board::is_visible(&self.state)
            && self.state.agent_board.refresh_at.is_none_or(|at| at <= now)
        {
            self.request_agent_board(Request::Board);
        }
    }

    pub(super) fn agent_board_deadline(&self) -> Option<Instant> {
        let panel = &self.state.agent_board;
        if panel.supported
            && panel.pending.is_none()
            && self.state.connection == ConnectionState::Connected
            && agent_board::is_visible(&self.state)
        {
            panel.refresh_at
        } else {
            None
        }
    }

    fn request_agent_board(&mut self, request: Request) {
        let panel = &mut self.state.agent_board;
        let Some(workspace_id) = self.state.active_workspace_id else {
            return;
        };
        if self.state.connection != ConnectionState::Connected
            || panel.workspace != Some(workspace_id)
            || !panel.supported
        {
            return;
        }
        if panel.pending.is_some() {
            if request != Request::Board {
                if panel.deferred.is_none() {
                    panel.deferred = Some(request);
                } else {
                    self.show_toast("Wait for the current agent board changes to finish.", false);
                }
            }
            return;
        }
        let ticket = Uuid::new_v4();
        panel.pending = Some(ticket);
        panel.refresh_at = Some(Instant::now() + Duration::from_secs(2));
        if !self.send_command(UiCommand::AgentBoard {
            workspace_id,
            ticket,
            request,
        }) {
            self.state.agent_board.pending = None;
        }
    }

    pub(super) fn receive_agent_board(
        &mut self,
        workspace: WorkspaceId,
        ticket: Uuid,
        result: Result<Board, String>,
    ) {
        let panel = &mut self.state.agent_board;
        if panel.workspace != Some(workspace)
            || self.state.active_workspace_id != Some(workspace)
            || panel.pending != Some(ticket)
        {
            return;
        }
        panel.pending = None;
        panel.refresh_at = Some(Instant::now() + Duration::from_secs(2));
        let next = panel.deferred.take();
        match result {
            Ok(board) => {
                panel.snapshot = Some(board);
                panel.error = None;
                if let Some(request) = next {
                    self.request_agent_board(request);
                }
            }
            Err(error) => {
                panel.error = Some(error);
                if next.is_some() {
                    self.show_toast(
                        "The waiting agent action was not sent. Try again after refreshing.",
                        true,
                    );
                }
            }
        }
        self.request_redraw();
    }

    pub(super) fn activate_agent_board(&mut self, action: Action) {
        let visible = agent_board::is_visible(&self.state);
        let narrow = self
            .viewport_metrics()
            .is_some_and(|m| (m.size.width as f32) < 820. * m.scale_factor);
        let max_first = if matches!(action, Action::Page(_)) {
            self.compute_current_layout()
                .and_then(|layout| layout.agent_board)
                .map_or(0, |board| board.max_first)
        } else {
            0
        };
        let panel = &mut self.state.agent_board;
        match action {
            Action::Toggle if visible => {
                panel.visible = Some(false);
                panel.focused = None;
                self.schedule_resize_flush();
            }
            Action::Toggle => self.open_agent_board(),
            Action::Tab(tab) => {
                panel.tab = tab;
                panel.first = 0;
                panel.focused = Some(Action::Tab(tab));
            }
            Action::Page(steps) => {
                panel.first = panel
                    .first
                    .min(max_first)
                    .saturating_add_signed(steps)
                    .min(max_first);
                panel.focused = Some(Action::Tab(panel.tab));
            }
            Action::Focus(pane) => {
                panel.focused = None;
                if narrow {
                    panel.visible = Some(false);
                }
                self.activate_session(HitTarget::SelectSession(pane));
            }
            request => {
                let request = match request {
                    Action::Join(pane) => Request::Join {
                        name: {
                            let id = pane.0.simple().to_string();
                            let short = format!("agent-{}", &id[..8]);
                            if panel.snapshot.as_ref().is_some_and(|board| {
                                board.participants.iter().any(|member| member.name == short)
                            }) {
                                format!("agent-{id}")
                            } else {
                                short
                            }
                        },
                        pane,
                    },
                    Action::Lead(name) => Request::SelectOrchestrator { name },
                    Action::Approve(task) => Request::Approve { task },
                    Action::Reject(task) => Request::Reject { task },
                    Action::Mode(mode) => Request::SetApprovalMode { mode },
                    _ => unreachable!(),
                };
                self.request_agent_board(request);
            }
        }
        self.request_redraw();
    }

    pub(super) fn agent_board_key(&mut self, key: &Key, repeat: bool) -> bool {
        let shortcut = (self.modifiers.control_key() || self.modifiers.super_key())
            && self.modifiers.shift_key()
            && matches!(key, Key::Character(letter) if letter.eq_ignore_ascii_case("g"));
        if shortcut && self.state.active_workspace_id.is_some() {
            if !repeat {
                self.activate_agent_board(Action::Toggle);
            }
            return true;
        }
        let Some(current) = self.state.agent_board.focused.clone() else {
            return false;
        };
        if !agent_board::is_visible(&self.state) {
            self.state.agent_board.focused = None;
            return false;
        }
        match key {
            Key::Named(NamedKey::Escape) => {
                self.state.agent_board.focused = None;
                self.request_redraw();
            }
            Key::Named(NamedKey::Enter | NamedKey::Space) if !repeat => {
                self.activate_agent_board(current)
            }
            Key::Named(NamedKey::Tab | NamedKey::ArrowUp | NamedKey::ArrowDown) => {
                let actions = self
                    .compute_current_layout()
                    .and_then(|layout| layout.agent_board)
                    .map(|board| {
                        board
                            .items
                            .into_iter()
                            .filter_map(|item| item.action)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let mut choices = vec![Action::Toggle];
                choices.extend(actions);
                let index = choices
                    .iter()
                    .position(|action| *action == current)
                    .unwrap_or(0);
                let backwards = self.modifiers.shift_key() || *key == Key::Named(NamedKey::ArrowUp);
                let next = if backwards {
                    (index + choices.len() - 1) % choices.len()
                } else {
                    (index + 1) % choices.len()
                };
                self.state.agent_board.focused = Some(choices[next].clone());
                self.request_redraw();
            }
            _ => {}
        }
        true
    }

    pub(super) fn agent_board_action_at(&self, metrics: ViewportMetrics) -> Option<Action> {
        let layout = self.layout_for(metrics);
        let (x, y) = self.pointer.position;
        if let Some(header) = layout.workspace_header
            && agent_board::header_button(
                header,
                metrics.scale_factor,
                layout.agent_board.is_some(),
            )
            .rect
            .contains(x, y)
        {
            return Some(Action::Toggle);
        }
        let board = layout.agent_board?;
        let painted = self.pointer.painted_agent_board.as_ref()?;
        if Some(painted.0) != self.state.active_workspace_id {
            return None;
        }
        let button = painted
            .1
            .items
            .iter()
            .find(|item| item.action.is_some() && item.rect.contains(x, y))?;
        if !board
            .items
            .iter()
            .any(|item| item.rect == button.rect && item.action == button.action)
        {
            return None;
        }
        button.action.clone()
    }
}
