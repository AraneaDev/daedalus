use super::{BoardScrollRegion, DaedalusApp, close_goal_lead_picker_unless};
use daedalus_proto::agent_bus::Outcome;
use daedalus_ui::agent_board::plans::back_action;
use daedalus_ui::agent_board::{
    self, Action, BoardLayout, ComposeBox, PlanAction, RequestAction, TeamAction, TeamField,
};
use daedalus_ui::input::SearchMove;
use winit::keyboard::{Key, NamedKey};

/// The focused action if the board still shows it, else the first action on
/// the board, else the requested one when no board is laid out.
fn reconcile_focus(board: Option<&BoardLayout>, requested: Action) -> Action {
    board
        .and_then(|board| {
            let mut actions = board.items.iter().filter_map(|item| item.action.as_ref());
            let first = actions.next()?;
            let still_visible = first == &requested || actions.any(|action| action == &requested);
            Some(if still_visible {
                requested.clone()
            } else {
                first.clone()
            })
        })
        .unwrap_or(requested)
}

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
            let action = self
                .state
                .agent_board
                .escape_action(self.state.workspaces.len() > 1);
            self.activate_agent_board(action);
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
        let current = reconcile_focus(board.as_ref(), requested);
        if !self.agent_board_field_key(key, text, repeat, board.as_ref(), &current) {
            self.agent_board_nav_key(key, repeat, board.as_ref(), current);
        }
        true
    }

    /// Keys typed while an editor field of the open editor has focus. Returns
    /// false when focus is not on such a field.
    fn agent_board_field_key(
        &mut self,
        key: &Key,
        text: Option<&str>,
        repeat: bool,
        board: Option<&BoardLayout>,
        current: &Action,
    ) -> bool {
        if let Some(which) = ComposeBox::of(current) {
            self.compose_key(which, key, text, repeat, board);
            return true;
        }
        if let Action::Field(field, session) = *current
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
                        board,
                        current.clone(),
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
        false
    }

    /// Keys typed while a message box has focus: the conversation's or the agent drawer's.
    /// Enter sends; the box holds one line.
    fn compose_key(
        &mut self,
        which: ComposeBox,
        key: &Key,
        text: Option<&str>,
        repeat: bool,
        board: Option<&BoardLayout>,
    ) {
        let primary = (self.modifiers.control_key() || self.modifiers.super_key())
            && !self.modifiers.alt_key();
        let panel = &mut self.state.agent_board;
        match key {
            Key::Character(ch) if primary && ch.eq_ignore_ascii_case("a") => {
                panel.compose_select_all(which)
            }
            Key::Character(ch) if primary && ch.eq_ignore_ascii_case("v") => {
                if let Some(text) = self.form_clipboard() {
                    self.agent_board_text(&text);
                }
            }
            Key::Character(ch)
                if primary && (ch.eq_ignore_ascii_case("c") || ch.eq_ignore_ascii_case("x")) =>
            {
                let selected = panel.compose_selected(which).to_owned();
                if !selected.is_empty() {
                    let cut = ch.eq_ignore_ascii_case("x");
                    match self.write_clipboard_text(selected) {
                        Ok(()) if cut => self.state.agent_board.compose_delete(which),
                        Ok(()) => {}
                        Err(error) => self.state.agent_board.set_compose_error(which, error),
                    }
                }
            }
            Key::Named(NamedKey::Backspace) if !primary => panel.compose_backspace(which),
            Key::Named(NamedKey::Delete) if !primary => panel.compose_delete(which),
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
                panel.compose_move(which, movement, self.modifiers.shift_key());
            }
            Key::Named(NamedKey::Enter) if repeat => {}
            Key::Named(NamedKey::Enter) => self.activate_agent_board(match which {
                ComposeBox::Conversation => Action::SendConversation,
                ComposeBox::Thread => Action::SendThread,
                // Enter in Shape name saves the shape. Elsewhere in the Start dialog it does
                // nothing: only the Start button opens agent terminals.
                ComposeBox::Team(TeamField::ShapeName) => Action::Team(TeamAction::SaveShape(
                    self.state
                        .agent_board
                        .team_draft
                        .as_ref()
                        .map_or_else(String::new, |draft| draft.shape_name.clone()),
                )),
                ComposeBox::Team(_) => return,
                ComposeBox::Decline => Action::AgentRequest(RequestAction::SendDecline),
            }),
            Key::Named(NamedKey::Tab | NamedKey::ArrowUp | NamedKey::ArrowDown) => {
                self.move_agent_board_focus(
                    board,
                    which.field(),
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
    }

    /// Scrolling, outcome toggles, picker navigation, activation and focus
    /// movement for every focus target that is not an editor field.
    fn agent_board_nav_key(
        &mut self,
        key: &Key,
        repeat: bool,
        board: Option<&BoardLayout>,
        current: Action,
    ) {
        if let Some(board) = board
            && !matches!(current, Action::Field(..))
            && let Key::Named(
                direction
                @ (NamedKey::PageUp | NamedKey::PageDown | NamedKey::Home | NamedKey::End),
            ) = key
            && self.scroll_agent_board_by_key(board, &current, *direction)
        {
            return;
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
            return;
        }
        if let Key::Named(direction @ (NamedKey::ArrowUp | NamedKey::ArrowDown)) = key
            && (self.move_participant_focus(&current, *direction == NamedKey::ArrowDown)
                || self.move_goal_lead_focus(&current, *direction == NamedKey::ArrowDown))
        {
            return;
        }
        match key {
            Key::Named(NamedKey::Enter | NamedKey::Space) if !repeat => {
                self.activate_agent_board(current)
            }
            Key::Named(NamedKey::Tab | NamedKey::ArrowUp | NamedKey::ArrowDown) => {
                let reverse = self.modifiers.shift_key() || *key == Key::Named(NamedKey::ArrowUp);
                self.move_agent_board_focus(board, current, reverse);
            }
            _ => {}
        }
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
        // Each region's controls join the order where the region starts, including the
        // ones scrolled out of view.
        let mut pending: Vec<_> = BoardScrollRegion::ALL
            .into_iter()
            .filter_map(|region| region.scroll(board).map(|scroll| (region, scroll)))
            .collect();
        let scrolled = |action: &Action| {
            BoardScrollRegion::ALL.into_iter().any(|region| {
                region
                    .scroll(board)
                    .is_some_and(|scroll| scroll.actions.contains(action))
            })
        };
        let mut choices = Vec::new();
        for item in &board.items {
            let visible = item.visible_rect();
            let (x, y) = (visible.x, visible.y);
            if let Some(index) = pending
                .iter()
                .position(|(_, scroll)| scroll.viewport.contains(x, y))
            {
                choices.extend(pending.remove(index).1.actions.iter());
            }
            let Some(action) = &item.action else { continue };
            if scrolled(action) {
                continue;
            }
            choices.push(action);
            // The drawer's header comes before its rows; its footer after them.
            if board.drawer().is_some_and(|drawer| drawer.contains(x, y))
                && let Some(index) = pending
                    .iter()
                    .position(|(region, _)| *region == BoardScrollRegion::Drawer)
            {
                choices.extend(pending.remove(index).1.actions.iter());
            }
        }
        for (_, scroll) in pending {
            choices.extend(scroll.actions.iter());
        }
        choices.retain(|action| !matches!(action, Action::Plan(PlanAction::SelectLead(..))));
        // An open header popover keeps Tab inside it until it closes.
        if let Some(popover) = board.popover {
            choices.retain(|action| {
                board.items.iter().any(|item| {
                    item.action.as_ref() == Some(*action)
                        && popover.contains(item.rect.x + 0.5, item.rect.y + 0.5)
                })
            });
        }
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
        let next = choices[next].clone();
        self.keep_board_offsets(board);
        self.focus_agent_board_with_anchor(next);
    }

    /// Holds every region at the offset it was drawn at, so moving focus scrolls only as
    /// far as the newly focused control needs.
    fn keep_board_offsets(&mut self, board: &BoardLayout) {
        for region in BoardScrollRegion::ALL {
            if let Some(scroll) = region.scroll(board) {
                region.keep(
                    &mut self.state.agent_board,
                    scroll.offset,
                    scroll.max_offset,
                );
                if region == BoardScrollRegion::Work {
                    self.state.agent_board.reveal_inspected_entry = false;
                }
            }
        }
    }

    pub(crate) fn scroll_agent_board_by_key(
        &mut self,
        board: &BoardLayout,
        current: &Action,
        direction: NamedKey,
    ) -> bool {
        // The region holding focus scrolls; an open drawer otherwise, then the work.
        let region = BoardScrollRegion::ALL
            .into_iter()
            .find(|region| {
                region
                    .scroll(board)
                    .is_some_and(|scroll| scroll.actions.contains(current))
            })
            .or_else(|| {
                [
                    BoardScrollRegion::Drawer,
                    BoardScrollRegion::Work,
                    BoardScrollRegion::Team,
                    BoardScrollRegion::Conversation,
                ]
                .into_iter()
                .find(|region| region.scroll(board).is_some())
            });
        let Some((region, scroll)) =
            region.and_then(|region| region.scroll(board).map(|scroll| (region, scroll)))
        else {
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
        let back = scroll.header_back.clone();
        let panel = &mut self.state.agent_board;
        region.keep(panel, offset, scroll.max_offset);
        let fallback = match region {
            BoardScrollRegion::Drawer => {
                if panel.editor.is_some() {
                    Action::CancelEdit
                } else if panel.plans.view.is_some() {
                    back_action(panel)
                } else if panel.details.is_some() {
                    Action::CloseDetails
                } else {
                    Action::CloseDrawer
                }
            }
            BoardScrollRegion::Work if panel.workspace_picker_return.is_some() => {
                Action::WorkspacePicker
            }
            BoardScrollRegion::NeedsYou
            | BoardScrollRegion::Work
            | BoardScrollRegion::Team
            | BoardScrollRegion::Conversation => {
                if region == BoardScrollRegion::Work {
                    panel.reveal_inspected_entry = false;
                }
                back.clone()
            }
        };
        if panel.focused.as_ref().is_some_and(|action| {
            scroll.actions.contains(action) && !scroll.keeps_focus(action, offset)
        }) {
            panel.focused = Some(if scroll.actions.contains(&fallback) {
                back
            } else {
                fallback
            });
        }
        self.request_redraw();
    }

    pub(crate) fn focus_agent_board(&mut self, action: Action) {
        if let Some(board) = self
            .compute_current_layout()
            .and_then(|layout| layout.agent_board)
        {
            self.keep_board_offsets(&board);
        }
        self.focus_agent_board_with_anchor(action);
    }

    fn focus_agent_board_with_anchor(&mut self, action: Action) {
        close_goal_lead_picker_unless(&mut self.state.agent_board.editor, &action);
        if let Action::Field(field, session) = action {
            self.activate_editor_field(field, session);
        } else {
            self.state.agent_board.focused = Some(action);
            self.request_redraw();
        }
    }

    /// Moves focus from a header action, such as Refresh board or Stop team, to "More
    /// actions" when the window is too narrow to show it, so the person and assistive tech find
    /// it on screen.
    pub(crate) fn retarget_header_focus(&mut self) {
        if !agent_board::is_visible(&self.state)
            || !self
                .state
                .agent_board
                .focused
                .as_ref()
                .is_some_and(agent_board::is_header_action)
        {
            return;
        }
        let Some(metrics) = self.viewport_metrics() else {
            return;
        };
        let viewport = (
            metrics.size.width,
            metrics.size.height,
            metrics.scale_factor.to_bits(),
        );
        if !agent_board::header_focus_check_due(&mut self.state, viewport) {
            return;
        }
        if let Some(target) = self
            .compute_current_layout()
            .and_then(|layout| layout.agent_board)
            .and_then(|board| board.header_focus(self.state.agent_board.focused.as_ref()))
        {
            self.state.agent_board.focused = Some(target);
        }
    }

    pub(crate) fn agent_board_text(&mut self, text: &str) -> bool {
        if !agent_board::is_visible(&self.state) {
            return false;
        }
        let panel = &mut self.state.agent_board;
        if let Some(which) = panel.focused.as_ref().and_then(ComposeBox::of) {
            panel.compose_insert(which, text);
            self.request_redraw();
            return true;
        }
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
