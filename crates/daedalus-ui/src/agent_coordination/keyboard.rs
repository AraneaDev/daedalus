use super::{BoardScrollRegion, DaedalusApp, close_goal_lead_picker_unless};
use daedalus_proto::agent_bus::Outcome;
use daedalus_ui::agent_board::plans::back_action;
use daedalus_ui::agent_board::{self, Action, BoardLayout, EditorKind, PlanAction};
use daedalus_ui::input::SearchMove;
use winit::keyboard::{Key, NamedKey};

impl DaedalusApp {
    pub(crate) fn agent_board_key(&mut self, key: &Key, text: Option<&str>, repeat: bool) -> bool {
        let shortcut = (self.modifiers.control_key() || self.modifiers.super_key())
            && self.modifiers.shift_key()
            && matches!(key, Key::Character(letter) if letter.eq_ignore_ascii_case("g"));
        if shortcut && self.state.active_workspace_id.is_some() {
            if !repeat {
                self.activate_agent_board(Action::Toggle);
            }
            return true;
        }
        if !agent_board::is_visible(&self.state) {
            self.state.agent_board.focused = None;
            return false;
        }
        if *key == Key::Named(NamedKey::Tab)
            && self.modifiers.control_key()
            && !self.modifiers.alt_key()
            && !self.modifiers.super_key()
        {
            return false;
        }
        if *key == Key::Named(NamedKey::Escape) {
            let panel = &self.state.agent_board;
            self.activate_agent_board(
                if self.state.workspaces.len() > 1 && panel.workspace_picker_return.is_some() {
                    Action::WorkspacePicker
                } else if panel.activity_participant_open {
                    Action::ActivityParticipantPicker
                } else if panel.inbox_picker_open {
                    Action::InboxPicker
                } else if panel.task_filter_open {
                    Action::TaskFilter
                } else if let Some(editor) = panel.editor.as_ref() {
                    if editor.plan_lead_open {
                        Action::Plan(PlanAction::GoalLeadPicker(editor.session))
                    } else if let Some(field) = editor.open_participant_picker
                        && !panel.editor_submitting()
                    {
                        Action::ParticipantPicker(field, editor.session)
                    } else {
                        Action::CancelEdit
                    }
                } else if panel.plans.view.is_some() {
                    back_action(panel)
                } else if panel.details.is_some() {
                    Action::CloseDetails
                } else {
                    Action::Toggle
                },
            );
            return true;
        }
        let requested = self
            .state
            .agent_board
            .focused
            .clone()
            .unwrap_or(Action::Toggle);
        let board = self
            .compute_current_layout()
            .and_then(|layout| layout.agent_board);
        let current = board
            .as_ref()
            .and_then(|board| {
                let mut actions = board.items.iter().filter_map(|item| item.action.as_ref());
                let first = actions.next()?;
                let still_visible =
                    first == &requested || actions.any(|action| action == &requested);
                Some(if still_visible {
                    requested.clone()
                } else {
                    first.clone()
                })
            })
            .unwrap_or(requested);
        if let Some(board) = &board
            && !matches!(current, Action::Field(..))
            && let Key::Named(
                direction
                @ (NamedKey::PageUp | NamedKey::PageDown | NamedKey::Home | NamedKey::End),
            ) = key
            && self.scroll_agent_board_by_key(board, &current, *direction)
        {
            return true;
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
                    editor.select_all(field)
                }
                Key::Character(ch) if primary && ch.eq_ignore_ascii_case("v") => {
                    if let Some(text) = self.form_clipboard() {
                        self.agent_board_text(&text);
                    }
                }
                Key::Character(ch)
                    if primary
                        && (ch.eq_ignore_ascii_case("c") || ch.eq_ignore_ascii_case("x")) =>
                {
                    self.copy_agent_board_selection(field, ch.eq_ignore_ascii_case("x"));
                }
                Key::Named(NamedKey::Backspace) if !primary => editor.backspace(field),
                Key::Named(NamedKey::Delete) if !primary => editor.delete(field),
                Key::Named(
                    direction @ (NamedKey::ArrowLeft
                    | NamedKey::ArrowRight
                    | NamedKey::Home
                    | NamedKey::End),
                ) if !self.modifiers.alt_key() => {
                    let movement = match direction {
                        NamedKey::ArrowLeft => SearchMove::Left,
                        NamedKey::ArrowRight => SearchMove::Right,
                        NamedKey::Home => SearchMove::Home,
                        _ => SearchMove::End,
                    };
                    editor.move_cursor(field, movement, self.modifiers.shift_key(), primary);
                }
                Key::Named(NamedKey::Enter) if repeat => {}
                Key::Named(NamedKey::Enter)
                    if field.is_multiline()
                        && self.modifiers.shift_key()
                        && !primary
                        && !self.modifiers.alt_key() =>
                {
                    editor.insert_text(field, "\n");
                }
                Key::Named(NamedKey::Enter) => self.activate_agent_board(Action::Submit),
                Key::Named(direction @ (NamedKey::PageUp | NamedKey::PageDown))
                    if field.is_multiline() =>
                {
                    editor.scroll_lines(field, *direction == NamedKey::PageUp);
                }
                Key::Named(NamedKey::Tab | NamedKey::ArrowUp | NamedKey::ArrowDown) => {
                    self.move_agent_board_focus(
                        board.as_ref(),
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
        if let (
            Action::SetOutcome(outcome),
            Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowRight),
        ) = (&current, key)
        {
            let next = Action::SetOutcome(match outcome {
                Outcome::Completed => Outcome::Blocked,
                Outcome::Blocked => Outcome::Completed,
            });
            self.state.agent_board.focused = Some(next.clone());
            self.activate_agent_board(next);
            return true;
        }
        if let Key::Named(direction @ (NamedKey::ArrowUp | NamedKey::ArrowDown)) = key
            && (self.move_task_filter_focus(&current, *direction == NamedKey::ArrowDown)
                || self.move_inbox_picker_focus(&current, *direction == NamedKey::ArrowDown)
                || self.move_participant_focus(&current, *direction == NamedKey::ArrowDown)
                || self.move_goal_lead_focus(&current, *direction == NamedKey::ArrowDown))
        {
            return true;
        }
        match key {
            Key::Named(NamedKey::Enter | NamedKey::Space) if !repeat => {
                self.activate_agent_board(current)
            }
            Key::Named(NamedKey::Tab | NamedKey::ArrowUp | NamedKey::ArrowDown) => {
                let reverse = self.modifiers.shift_key() || *key == Key::Named(NamedKey::ArrowUp);
                self.move_agent_board_focus(board.as_ref(), current, reverse);
            }
            _ => {}
        }
        true
    }

    fn move_inbox_picker_focus(&mut self, current: &Action, forward: bool) -> bool {
        let panel = &self.state.agent_board;
        if !matches!(current, Action::InboxPicker | Action::Inbox(_)) {
            return false;
        }
        if !panel.inbox_picker_open {
            if forward && *current == Action::InboxPicker {
                self.activate_agent_board(Action::InboxPicker);
                return true;
            }
            return false;
        }
        let Some(board) = &panel.snapshot else {
            return false;
        };
        let choices = std::iter::once(Action::InboxPicker)
            .chain(
                board
                    .participants
                    .iter()
                    .map(|member| Action::Inbox(member.name.clone())),
            )
            .collect::<Vec<_>>();
        let current = choices
            .iter()
            .position(|choice| choice == current)
            .unwrap_or_default();
        let next = if forward {
            (current + 1).min(choices.len() - 1)
        } else {
            current.saturating_sub(1)
        };
        self.focus_agent_board(choices[next].clone());
        true
    }

    fn move_task_filter_focus(&mut self, current: &Action, forward: bool) -> bool {
        let panel = &self.state.agent_board;
        if !matches!(current, Action::TaskFilter | Action::Filter(_)) {
            return false;
        }
        if !panel.task_filter_open {
            if forward && *current == Action::TaskFilter {
                self.activate_agent_board(Action::TaskFilter);
                return true;
            }
            return false;
        }
        let Some(board) = &panel.snapshot else {
            return false;
        };
        let choices = [Action::TaskFilter, Action::Filter(None)]
            .into_iter()
            .chain(
                board
                    .participants
                    .iter()
                    .map(|member| Action::Filter(Some(member.name.clone()))),
            )
            .collect::<Vec<_>>();
        let index = choices
            .iter()
            .position(|choice| choice == current)
            .unwrap_or_default();
        let next = if forward {
            (index + 1).min(choices.len() - 1)
        } else {
            index.saturating_sub(1)
        };
        self.focus_agent_board(choices[next].clone());
        true
    }

    fn move_participant_focus(&mut self, current: &Action, forward: bool) -> bool {
        let (field, session) = match current {
            Action::ParticipantPicker(field, session)
            | Action::SelectParticipant(field, session, _) => (*field, *session),
            _ => return false,
        };
        let panel = &self.state.agent_board;
        let (Some(editor), Some(snapshot)) = (&panel.editor, &panel.snapshot) else {
            return false;
        };
        if editor.session != session {
            return false;
        }
        let picker = Action::ParticipantPicker(field, session);
        if editor.open_participant_picker != Some(field) {
            if !forward || current != &picker {
                return false;
            }
            self.activate_agent_board(picker);
            return true;
        }
        let choices: Vec<_> = std::iter::once(picker)
            .chain(
                editor
                    .kind
                    .participants(field, snapshot)
                    .map(|member| Action::SelectParticipant(field, session, member.name.clone())),
            )
            .collect();
        let index = choices
            .iter()
            .position(|choice| choice == current)
            .unwrap_or_default();
        let next = if forward {
            (index + 1).min(choices.len() - 1)
        } else {
            index.saturating_sub(1)
        };
        self.focus_agent_board(choices[next].clone());
        true
    }

    fn move_goal_lead_focus(&mut self, current: &Action, forward: bool) -> bool {
        let session = match current {
            Action::Plan(
                PlanAction::GoalLeadPicker(session) | PlanAction::SelectLead(session, _),
            ) => *session,
            _ => return false,
        };
        let panel = &self.state.agent_board;
        let (Some(editor), Some(board)) = (&panel.editor, &panel.plans.board) else {
            return false;
        };
        if editor.session != session {
            return false;
        }
        let picker = Action::Plan(PlanAction::GoalLeadPicker(session));
        if !editor.plan_lead_open {
            if forward && current == &picker {
                self.activate_agent_board(picker);
                return true;
            }
            return false;
        }
        let options: Vec<_> = std::iter::once(picker)
            .chain(
                board
                    .participants
                    .iter()
                    .filter(|member| member.online)
                    .map(|member| {
                        Action::Plan(PlanAction::SelectLead(session, member.name.clone()))
                    }),
            )
            .collect();
        let index = options
            .iter()
            .position(|option| option == current)
            .unwrap_or_default();
        let next = if forward {
            (index + 1).min(options.len() - 1)
        } else {
            index.saturating_sub(1)
        };
        self.focus_agent_board(options[next].clone());
        true
    }

    fn move_agent_board_focus(
        &mut self,
        board: Option<&BoardLayout>,
        current: Action,
        reverse: bool,
    ) {
        let Some(board) = board else { return };
        let mut choices = Vec::new();
        let mut list = board.list_scroll.as_ref();
        for item in &board.items {
            let visible = item.visible_rect();
            let position = (visible.x, visible.y);
            let inspector_back =
                matches!(item.action, Some(Action::CloseDetails | Action::CancelEdit))
                    && board
                        .inspector
                        .is_some_and(|bounds| bounds.contains(position.0, position.1));
            if list.is_some_and(|scroll| {
                scroll.viewport.contains(position.0, position.1)
                    || inspector_back
                    || board
                        .editor_footer
                        .is_some_and(|footer| footer.contains(position.0, position.1))
            }) && let Some(scroll) = list.take()
            {
                choices.extend(scroll.actions.iter());
            }
            let Some(action) = &item.action else { continue };
            if board
                .list_scroll
                .as_ref()
                .is_some_and(|scroll| scroll.actions.contains(action))
                || board
                    .inspector_scroll
                    .as_ref()
                    .is_some_and(|scroll| scroll.actions.contains(action))
            {
                continue;
            }
            choices.push(action);
            if inspector_back && let Some(scroll) = &board.inspector_scroll {
                choices.extend(scroll.actions.iter());
            }
        }
        if let Some(scroll) = list {
            choices.extend(scroll.actions.iter());
        }
        choices.retain(|action| !matches!(action, Action::Plan(PlanAction::SelectLead(..))));
        if choices.is_empty() {
            return;
        }
        let current = match current {
            Action::Plan(PlanAction::SelectLead(session, _)) => {
                Action::Plan(PlanAction::GoalLeadPicker(session))
            }
            action => action,
        };
        let index = choices
            .iter()
            .position(|action| *action == &current)
            .unwrap_or(0);
        let next = if reverse {
            (index + choices.len() - 1) % choices.len()
        } else {
            (index + 1) % choices.len()
        };
        if let Some(scroll) = &board.inspector_scroll {
            self.state.agent_board.inspector_offset = scroll.offset;
        }
        let anchor = board.list_scroll.as_ref().map(|scroll| scroll.offset);
        self.focus_agent_board_with_anchor(choices[next].clone(), anchor);
    }

    pub(crate) fn scroll_agent_board_by_key(
        &mut self,
        board: &BoardLayout,
        current: &Action,
        direction: NamedKey,
    ) -> bool {
        let inspector = board.inspector_scroll.as_ref().filter(|scroll| {
            board.list_scroll.is_none()
                || matches!(
                    current,
                    Action::CloseDetails
                        | Action::CancelEdit
                        | Action::Submit
                        | Action::RefreshInbox(_)
                        | Action::Edit(EditorKind::Message)
                )
                || scroll.actions.contains(current)
        });
        let (region, scroll) = if let Some(scroll) = inspector {
            (BoardScrollRegion::Inspector, Some(scroll))
        } else {
            (BoardScrollRegion::List, board.list_scroll.as_ref())
        };
        let Some(scroll) = scroll else {
            return false;
        };
        let next = match direction {
            NamedKey::Home => 0.,
            NamedKey::End => scroll.max_offset,
            NamedKey::PageUp => scroll.offset - scroll.page_step(),
            NamedKey::PageDown => scroll.offset + scroll.page_step(),
            _ => return false,
        };
        self.scroll_agent_board(region, scroll, next);
        true
    }

    pub(crate) fn scroll_agent_board(
        &mut self,
        region: BoardScrollRegion,
        scroll: &agent_board::BoardScroll,
        requested: f32,
    ) {
        let offset = requested.clamp(0., scroll.max_offset);
        if offset == scroll.offset {
            return;
        }
        let panel = &mut self.state.agent_board;
        let fallback = match region {
            BoardScrollRegion::Inspector => {
                panel.inspector_offset = offset;
                if panel
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.kind == EditorKind::NewGoal)
                {
                    Action::CancelEdit
                } else {
                    Action::CloseDetails
                }
            }
            BoardScrollRegion::List => {
                panel.list_offset = offset;
                panel.reveal_inspected_entry = false;
                if panel.workspace_picker_return.is_some() {
                    Action::WorkspacePicker
                } else if panel.editor.as_ref().is_some_and(|editor| {
                    editor.kind.is_plan() && editor.kind != EditorKind::NewGoal
                }) {
                    Action::CancelEdit
                } else if panel.plans.view.is_some() {
                    back_action(panel)
                } else {
                    Action::Toggle
                }
            }
        };
        if panel.focused.as_ref().is_some_and(|action| {
            scroll.actions.contains(action) && !scroll.keeps_focus(action, offset)
        }) {
            panel.focused = Some(if scroll.actions.contains(&fallback) {
                Action::Toggle
            } else {
                fallback
            });
        }
        self.request_redraw();
    }

    pub(crate) fn focus_agent_board(&mut self, action: Action) {
        let board = self
            .compute_current_layout()
            .and_then(|layout| layout.agent_board);
        if let Some(scroll) = board
            .as_ref()
            .and_then(|board| board.inspector_scroll.as_ref())
        {
            self.state.agent_board.inspector_offset = scroll.offset;
        }
        let anchor = board
            .as_ref()
            .and_then(|board| board.list_scroll.as_ref())
            .map(|scroll| scroll.offset);
        self.focus_agent_board_with_anchor(action, anchor);
    }

    fn focus_agent_board_with_anchor(&mut self, action: Action, anchor: Option<f32>) {
        close_goal_lead_picker_unless(&mut self.state.agent_board.editor, &action);
        if let Some(first) = anchor {
            self.state.agent_board.list_offset = first;
            self.state.agent_board.reveal_inspected_entry = false;
        }
        if !matches!(action, Action::TaskFilter | Action::Filter(_))
            && std::mem::take(&mut self.state.agent_board.task_filter_open)
        {
            self.state.agent_board.list_offset = 0.;
        }
        if !matches!(action, Action::InboxPicker | Action::Inbox(_))
            && std::mem::take(&mut self.state.agent_board.inbox_picker_open)
        {
            self.state.agent_board.list_offset = 0.;
        }
        if let Action::Field(field, session) = action {
            self.activate_editor_field(field, session);
        } else {
            self.state.agent_board.focused = Some(action);
            self.request_redraw();
        }
    }

    pub(crate) fn agent_board_text(&mut self, text: &str) -> bool {
        if !agent_board::is_visible(&self.state) {
            return false;
        }
        let panel = &mut self.state.agent_board;
        if panel.editor_submitting() {
            return true;
        }
        let (Some(Action::Field(field, session)), Some(editor)) =
            (&panel.focused, &mut panel.editor)
        else {
            return panel.visible == Some(true);
        };
        if editor.session != *session {
            return false;
        }
        if let Some(text) = field.filter_input(text) {
            editor.insert_text(*field, &text);
            self.request_redraw();
        }
        true
    }
}
