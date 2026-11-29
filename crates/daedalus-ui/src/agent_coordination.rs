use super::{DaedalusApp, ViewportMetrics};
use daedalus_proto::WorkspaceId;
use daedalus_proto::agent_bus::{Board, Event, EventPage, Reply, Request};
use daedalus_ui::agent_board::{self, Action, Editor, Tab};
use daedalus_ui::bridge::UiCommand;
use daedalus_ui::layout::HitTarget;
use daedalus_ui::state::ConnectionState;
use std::time::{Duration, Instant};
use uuid::Uuid;
use winit::keyboard::{Key, NamedKey};

mod plans;

impl DaedalusApp {
    pub(super) fn open_agent_board(&mut self) {
        let panel = &mut self.state.agent_board;
        panel.visible = Some(true);

        panel.focused = Some(Action::Toggle);
        self.save_workspace_view(|view| view.board = Some(true));
        self.schedule_resize_flush();
        self.request_redraw();
    }

    pub(super) fn poll_agent_board(&mut self, now: Instant) {
        let id = self.state.active_workspace_id;
        let panel = &mut self.state.agent_board;
        if panel.workspace != id {
            let initial = panel.workspace.is_none();
            let saved = id
                .map(|id| self.preferences.workspace(id))
                .unwrap_or_default();
            self.state.sidebar_override = saved.sidebar.or(if initial {
                self.state.sidebar_override
            } else {
                None
            });
            *panel = agent_board::AgentBoard {
                workspace: id,
                supported: panel.supported,
                plans_supported: panel.plans_supported,
                visible: saved.board.or(if initial { panel.visible } else { None }),
                focused: if initial { panel.focused.take() } else { None },
                tab: saved.board_tab,
                ..Default::default()
            };
        }
        if self.state.connection == ConnectionState::Connected
            && self.state.agent_board.supported
            && self.state.agent_board.pending.is_none()
            && agent_board::is_visible(&self.state)
            && self.state.agent_board.refresh_at.is_none_or(|at| at <= now)
        {
            let panel = &self.state.agent_board;
            let request = match panel.tab {
                Tab::Activity => Request::Timeline {
                    after: panel.timeline_cursor,
                },
                Tab::Inbox => {
                    panel
                        .inbox_member
                        .as_ref()
                        .map_or(Request::Board, |name| Request::Inbox {
                            name: name.clone(),
                            after: panel.inbox_cursor,
                        })
                }
                _ => Request::Board,
            };
            self.request_agent_board(request);
        }
        self.poll_agent_plan(now);
    }

    pub(super) fn agent_board_deadline(&self) -> Option<Instant> {
        if self.state.connection != ConnectionState::Connected
            || !agent_board::is_visible(&self.state)
        {
            return None;
        }
        let panel = &self.state.agent_board;
        let standalone = panel
            .refresh_at
            .filter(|_| panel.supported && panel.pending.is_none());
        standalone
            .into_iter()
            .chain(
                panel
                    .plans
                    .refresh_at
                    .filter(|_| panel.plans_supported && panel.plans.pending.is_none()),
            )
            .min()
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
        panel.active_request = Some(request.clone());
        panel.refresh_at = Some(Instant::now() + Duration::from_secs(2));
        if !self.send_command(UiCommand::AgentBoard {
            workspace_id,
            ticket,
            request,
        }) {
            self.state.agent_board.pending = None;
            self.state.agent_board.active_request = None;
        }
    }

    pub(super) fn receive_agent_detail(
        &mut self,
        workspace: WorkspaceId,
        ticket: Uuid,
        reply: Reply,
    ) {
        let panel = &mut self.state.agent_board;
        if panel.workspace != Some(workspace) || panel.pending != Some(ticket) {
            return;
        }
        match reply {
            Reply::Inbox { tasks, messages } if matches!(&panel.active_request, Some(Request::Inbox { name, .. }) if panel.inbox_member.as_ref() == Some(name)) =>
            {
                panel.inbox_tasks = tasks;
                panel.inbox_gap |= messages.gap;
                panel.inbox_cursor = merge_events(&mut panel.inbox_events, messages);
            }
            Reply::Timeline { page } => {
                panel.timeline_gap |= page.gap;
                panel.timeline_cursor = merge_events(&mut panel.timeline, page);
            }
            Reply::Claimed { task: None } => self.show_toast("No task is ready to claim.", false),
            _ => {}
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
        let active = panel.active_request.take();
        panel.refresh_at = Some(Instant::now() + Duration::from_secs(2));
        let next = panel.deferred.take();
        match result {
            Ok(board) => {
                panel.snapshot = Some(board);
                panel.error = None;
                if panel
                    .editor
                    .as_ref()
                    .and_then(|editor| editor.request().ok())
                    .is_some_and(|request| active == Some(request))
                {
                    panel.editor = None;
                    panel.focused = Some(Action::Tab(panel.tab));
                }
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
                self.save_workspace_view(|view| view.board = Some(false));
                self.schedule_resize_flush();
            }
            Action::Toggle => self.open_agent_board(),
            Action::Tab(tab) => {
                panel.tab = tab;
                panel.first = 0;
                panel.focused = Some(Action::Tab(tab));
                if tab == Tab::Activity {
                    let after = panel.timeline_cursor;
                    self.request_agent_board(Request::Timeline { after });
                }
                self.save_workspace_view(|view| view.board_tab = tab);
            }
            Action::Inbox(name) => {
                panel.tab = Tab::Inbox;
                panel.focused = Some(Action::Tab(Tab::Inbox));
                panel.first = 0;
                if panel.inbox_member.as_ref() != Some(&name) {
                    panel.inbox_member = Some(name.clone());
                    panel.inbox_tasks.clear();
                    panel.inbox_events.clear();
                    panel.inbox_cursor = 0;
                    panel.inbox_gap = false;
                }
                let after = panel.inbox_cursor;
                self.request_agent_board(Request::Inbox { name, after });
                self.save_workspace_view(|view| view.board_tab = Tab::Inbox);
            }
            Action::Plan(action) => self.activate_plan(action),
            Action::Edit(kind) if kind.is_plan() => self.open_plan_editor(kind),
            Action::Edit(kind) => {
                if let Some(snapshot) = panel.snapshot.as_ref() {
                    let editor = Editor::new(kind, snapshot);
                    panel.focused = editor
                        .fields()
                        .first()
                        .map(|field| Action::Field(*field, editor.session));
                    panel.editor = Some(editor);
                    panel.error = None;
                }
            }
            Action::Field(field, session) => {
                if let Some(editor) = panel
                    .editor
                    .as_mut()
                    .filter(|editor| editor.session == session)
                {
                    if panel.focused.as_ref() != Some(&Action::Field(field, session)) {
                        editor.select_all();
                    }
                    panel.focused = Some(Action::Field(field, session));
                }
            }
            Action::SetField(field, session, text) => {
                if let Some(editor) = panel
                    .editor
                    .as_mut()
                    .filter(|editor| editor.session == session)
                {
                    editor.set_value(field, text);
                    panel.focused = Some(Action::Field(field, session));
                }
            }
            Action::SetOutcome(outcome) => {
                if let Some(editor) = panel.editor.as_mut() {
                    editor.outcome = outcome;
                }
            }
            Action::CancelEdit => {
                let plan = panel
                    .editor
                    .take()
                    .is_some_and(|editor| editor.kind.is_plan());
                panel.focused = if plan {
                    panel.first = 0;
                    Some(plans::back_action(panel.plans.view.as_ref()))
                } else {
                    Some(Action::Tab(panel.tab))
                };
                if plan {
                    self.schedule_resize_flush();
                }
            }
            Action::Submit
                if panel
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.kind.is_plan()) =>
            {
                self.submit_plan_editor();
            }
            Action::Submit => {
                if let Some(editor) = panel.editor.as_mut() {
                    match editor.request() {
                        Ok(request) => self.request_agent_board(request),
                        Err(error) => editor.error = Some(error),
                    }
                }
            }
            Action::Page(steps) => {
                panel.first = panel
                    .first
                    .min(max_first)
                    .saturating_add_signed(steps)
                    .min(max_first);
                panel.focused = if panel
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.kind.is_plan())
                {
                    Some(Action::CancelEdit)
                } else if panel.plans.view.is_some() {
                    Some(plans::back_action(panel.plans.view.as_ref()))
                } else {
                    Some(Action::Tab(panel.tab))
                };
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
                    Action::Request(request) => request,
                    _ => unreachable!(),
                };
                self.request_agent_board(request);
            }
        }
        self.request_redraw();
    }

    pub(super) fn agent_board_key(&mut self, key: &Key, text: Option<&str>, repeat: bool) -> bool {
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
        if *key == Key::Named(NamedKey::Escape) {
            if self.state.agent_board.editor.is_some() {
                self.activate_agent_board(Action::CancelEdit);
                return true;
            }
            if let Some(view) = &self.state.agent_board.plans.view {
                self.activate_agent_board(plans::back_action(Some(view)));
                return true;
            }
        }
        if let Action::Field(field, session) = current
            && let Some(editor) = self
                .state
                .agent_board
                .editor
                .as_mut()
                .filter(|editor| editor.session == session)
        {
            let primary = (self.modifiers.control_key() || self.modifiers.super_key())
                && !self.modifiers.alt_key();
            match key {
                Key::Character(ch) if primary && ch.eq_ignore_ascii_case("a") => {
                    editor.select_all()
                }
                Key::Character(ch) if primary && ch.eq_ignore_ascii_case("v") => {
                    if let Some(text) = self.form_clipboard() {
                        self.agent_board_text(&text);
                    }
                }
                Key::Named(NamedKey::Backspace) if !primary => editor.backspace(field),
                Key::Named(NamedKey::Enter) if !repeat => self.activate_agent_board(Action::Submit),
                Key::Named(NamedKey::Tab | NamedKey::ArrowUp | NamedKey::ArrowDown) => {
                    self.move_agent_board_focus(
                        current,
                        self.modifiers.shift_key() || *key == Key::Named(NamedKey::ArrowUp),
                    );
                }
                _ if !primary && !self.modifiers.alt_key() => {
                    if let Some(text) = text.or_else(|| key.to_text()) {
                        self.agent_board_text(text);
                    }
                }
                _ => {}
            }
            self.request_redraw();
            return true;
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
                let reverse = self.modifiers.shift_key() || *key == Key::Named(NamedKey::ArrowUp);
                self.move_agent_board_focus(current, reverse);
            }
            _ => {}
        }
        true
    }

    fn move_agent_board_focus(&mut self, current: Action, reverse: bool) {
        let mut choices = vec![Action::Toggle];
        if let Some(board) = self
            .compute_current_layout()
            .and_then(|layout| layout.agent_board)
        {
            choices.extend(
                board
                    .items
                    .into_iter()
                    .filter(|item| item.rect.bottom() <= board.bounds.bottom())
                    .filter_map(|item| item.action),
            );
        }
        let index = choices
            .iter()
            .position(|action| *action == current)
            .unwrap_or(0);
        let next = if reverse {
            (index + choices.len() - 1) % choices.len()
        } else {
            (index + 1) % choices.len()
        };
        let next = choices[next].clone();
        if matches!(next, Action::Field(..)) {
            self.activate_agent_board(next);
        } else {
            self.state.agent_board.focused = Some(next);
            self.request_redraw();
        }
    }

    pub(super) fn agent_board_text(&mut self, text: &str) -> bool {
        let panel = &mut self.state.agent_board;
        let (Some(Action::Field(field, session)), Some(editor)) =
            (&panel.focused, &mut panel.editor)
        else {
            return false;
        };
        if editor.session != *session {
            return false;
        }
        if let Some(text) = daedalus_ui::input::filter_modal_text(text, true) {
            editor.append(*field, &text);
            self.request_redraw();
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
        if Some(painted.0) != self.state.active_workspace_id
            || painted.1.editor_session != board.editor_session
        {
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

fn merge_events(events: &mut Vec<Event>, page: EventPage) -> u64 {
    if page.gap {
        events.clear();
    }
    let last = events.last().map_or(0, |event| event.sequence);
    events.extend(
        page.events
            .into_iter()
            .filter(|event| event.sequence > last),
    );
    if events.len() > 120 {
        events.drain(..events.len() - 120);
    }
    page.cursor
}
