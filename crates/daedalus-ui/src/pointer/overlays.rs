use super::{DaedalusApp, ViewportMetrics};
use daedalus_ui::input::{StopWorkspaceAction, TerminalCloseAction, UiAction};
use daedalus_ui::layout::Rect;
use daedalus_ui::layout::overlays::{
    WorktreeListLayout, close_dialog_rect, close_modal_cancel_rect, close_modal_compose_rect,
    close_modal_confirm_rect, close_modal_force_rect, close_modal_team_worktrees_rect,
    close_modal_worktree_rect, search_control_rect, worktree_branch_intents, worktree_button_rects,
    worktree_input_rect, worktree_target_rects,
};
use daedalus_ui::layout::picker::{
    ChoicePickerLayout, PickerRow, action_palette_choices_layout, choice_picker_layout,
};
use daedalus_ui::settings::SettingsAction;
use daedalus_ui::state::{
    ActiveOverlay, AppState, ConnectionState, SearchControl, WorktreeModalState,
};
use daedalus_ui::workspace_form::WorkspaceFormAction;

enum OverlayClick {
    Feedback(daedalus_ui::state::feedback::Control),
    Consumed,
    Redraw,
    Setup(daedalus_ui::setup_review::SetupAction),
    WorkspaceForm(WorkspaceFormAction),
    Settings(SettingsAction),
    ConfirmAction,
    Action(UiAction),
}

fn handle_overlay_click(
    state: &mut AppState,
    (x, y): (f32, f32),
    width: f32,
    height: f32,
    scale: f32,
) -> Option<OverlayClick> {
    let effect = match state.active_overlay()? {
        ActiveOverlay::Feedback => {
            use daedalus_ui::state::feedback::{Control, Layout};
            let layout = Layout::new(width, height, scale);
            if let Some((control, _)) = layout.buttons.into_iter().find(|(_, r)| r.contains(x, y)) {
                OverlayClick::Feedback(control)
            } else if layout.editor.contains(x, y) {
                OverlayClick::Feedback(Control::Editor)
            } else {
                OverlayClick::Consumed
            }
        }
        ActiveOverlay::ReleaseNotes => {
            let (modal, [_, close]) =
                daedalus_ui::layout::overlays::confirmation_rects(width, height, scale);
            if close.contains(x, y) || !modal.contains(x, y) {
                OverlayClick::Action(UiAction::ReleaseNotes(None))
            } else {
                OverlayClick::Consumed
            }
        }
        ActiveOverlay::LocalAction => {
            let (_, [decline, approve]) =
                daedalus_ui::layout::overlays::local_action_rects(width, height, scale);
            confirm_pair_click(
                (approve, UiAction::DecideLocalAction(true)),
                (decline, UiAction::DecideLocalAction(false)),
                x,
                y,
            )
        }
        ActiveOverlay::FailureRecipients => {
            let choices = state.failure_recipients()?;
            let layout = choice_picker_layout(
                width,
                height,
                scale,
                choices.agents.len(),
                choices.selected,
                false,
            );
            if !layout.modal.contains(x, y) {
                OverlayClick::Action(UiAction::FailureRecipientCancel)
            } else if let Some(index) = clicked_choice(&layout, x, y) {
                state.select_failure_recipient(index);
                OverlayClick::Action(UiAction::FailureRecipientConfirm)
            } else {
                OverlayClick::Redraw
            }
        }
        ActiveOverlay::SetupReview => {
            OverlayClick::Setup(state.setup_review.click(x, y, width, height, scale))
        }
        ActiveOverlay::WorkspaceForm => {
            OverlayClick::WorkspaceForm(state.workspace_form.click(x, y, width, height, scale))
        }
        ActiveOverlay::Settings => {
            let pending = state.widget_actions_pending();
            OverlayClick::Settings(
                state
                    .settings
                    .click_with_widget_pending(x, y, width, height, scale, pending),
            )
        }
        ActiveOverlay::ActionPalette => {
            let layout = action_palette_choices_layout(width, height, scale, state);
            match choice_list_click(&layout, state.action_palette.has_query(), x, y) {
                ChoiceListHit::Close => OverlayClick::Action(UiAction::ActionPaletteCancel),
                ChoiceListHit::Outside => {
                    state.action_palette.close();
                    OverlayClick::Redraw
                }
                ChoiceListHit::Query => OverlayClick::Action(UiAction::CommandPaletteFocusQuery),
                ChoiceListHit::Choice(index) => {
                    state.action_palette.selected_index = index;
                    OverlayClick::ConfirmAction
                }
                ChoiceListHit::Inside => OverlayClick::Consumed,
            }
        }
        ActiveOverlay::AgentPicker => {
            let layout = choice_picker_layout(
                width,
                height,
                scale,
                state.picker.choice_count(),
                state.picker.selected_index,
                false,
            );
            match choice_list_click(&layout, false, x, y) {
                ChoiceListHit::Close => OverlayClick::Action(UiAction::PickerCancel),
                ChoiceListHit::Outside => {
                    state.picker.close();
                    OverlayClick::Redraw
                }
                ChoiceListHit::Choice(index) => {
                    state.picker.selected_index = index;
                    OverlayClick::Action(UiAction::PickerAdd)
                }
                ChoiceListHit::Query | ChoiceListHit::Inside => OverlayClick::Consumed,
            }
        }
        ActiveOverlay::Worktree => {
            OverlayClick::Action(worktree_click(state, (x, y), width, height, scale))
        }
        ActiveOverlay::CloseWorkspace => {
            let modal = close_dialog_rect(width, height, scale, &state.close_modal);
            OverlayClick::Action(close_modal_click(modal, &state.close_modal, scale, x, y))
        }
        ActiveOverlay::CloseTerminal => {
            if state.terminal_close_modal.submitting {
                return Some(OverlayClick::Consumed);
            }
            let (_, [cancel, confirm]) =
                daedalus_ui::layout::overlays::confirmation_rects(width, height, scale);
            confirm_pair_click(
                (cancel, UiAction::TerminalClose(TerminalCloseAction::Cancel)),
                (
                    confirm,
                    UiAction::TerminalClose(TerminalCloseAction::Confirm),
                ),
                x,
                y,
            )
        }
        ActiveOverlay::StopWorkspace => {
            if state.stop_workspace_modal.submitting {
                return Some(OverlayClick::Consumed);
            }
            let (_, [cancel, confirm]) =
                daedalus_ui::layout::overlays::confirmation_rects(width, height, scale);
            confirm_pair_click(
                (cancel, UiAction::WorkspaceStop(StopWorkspaceAction::Cancel)),
                (
                    confirm,
                    UiAction::WorkspaceStop(StopWorkspaceAction::Confirm),
                ),
                x,
                y,
            )
        }
        ActiveOverlay::Search => return None,
    };
    Some(effect)
}

/// A two-button confirmation: the first button that contains the click wins, in the
/// order given; any other click is swallowed by the modal.
fn confirm_pair_click(
    (first, first_action): (Rect, UiAction),
    (second, second_action): (Rect, UiAction),
    x: f32,
    y: f32,
) -> OverlayClick {
    if first.contains(x, y) {
        OverlayClick::Action(first_action)
    } else if second.contains(x, y) {
        OverlayClick::Action(second_action)
    } else {
        OverlayClick::Consumed
    }
}

fn clicked_choice(layout: &ChoicePickerLayout, x: f32, y: f32) -> Option<usize> {
    layout.visible_rows().find_map(|(rect, row)| match row {
        PickerRow::Choice(index) if rect.contains(x, y) => Some(index),
        _ => None,
    })
}

/// Where a click landed in a choice list with a close button.
enum ChoiceListHit {
    Close,
    Outside,
    Query,
    Choice(usize),
    Inside,
}

/// Hit-tests a choice list in its order: close button, outside the modal, the query
/// field (only when `query` is set), a choice row, anywhere else inside.
fn choice_list_click(layout: &ChoicePickerLayout, query: bool, x: f32, y: f32) -> ChoiceListHit {
    if layout.close().contains(x, y) {
        ChoiceListHit::Close
    } else if !layout.modal.contains(x, y) {
        ChoiceListHit::Outside
    } else if query && layout.query().contains(x, y) {
        ChoiceListHit::Query
    } else if let Some(index) = clicked_choice(layout, x, y) {
        ChoiceListHit::Choice(index)
    } else {
        ChoiceListHit::Inside
    }
}

fn worktree_click(
    state: &AppState,
    (x, y): (f32, f32),
    width: f32,
    height: f32,
    scale: f32,
) -> UiAction {
    let worktree = &state.worktree_modal;
    let count = worktree.worktrees.len();
    let (modal, list) =
        WorktreeListLayout::for_view(width, height, scale, count, worktree.checkout_scroll);
    if worktree_input_rect(modal, scale).contains(x, y) {
        return UiAction::WorktreeFocus(daedalus_ui::state::WorktreeControl::Branch);
    }
    if state.daemon_features.worktree_target {
        for ((control, ..), rect) in worktree
            .target_fields()
            .into_iter()
            .zip(worktree_target_rects(modal, scale))
        {
            if rect.contains(x, y) {
                return UiAction::WorktreeFocus(control);
            }
        }
    }
    for (intent, rect) in WorktreeModalState::BRANCH_INTENTS
        .into_iter()
        .zip(worktree_branch_intents(modal, scale))
    {
        if rect.contains(x, y) {
            return UiAction::WorktreeSelectBranch(intent);
        }
    }
    if state.daemon_features.worktree_discovery && state.connection == ConnectionState::Connected {
        if !worktree.submitting
            && let Some(index) = list
                .visible
                .clone()
                .find(|index| list.row(*index).contains(x, y))
        {
            return UiAction::WorktreeOpenCheckout(worktree.worktrees[index].path.clone());
        }
        if worktree.discovery_error.is_some() && list.row(0).contains(x, y) {
            return UiAction::WorktreeRefresh;
        }
    }
    worktree_modal_click(modal, scale, state.can_create_worktree(), x, y)
}

pub(super) fn search_click(bar: Rect, x: f32, y: f32) -> Option<UiAction> {
    if !bar.contains(x, y) {
        return None;
    }
    SearchControl::ORDER
        .into_iter()
        .find(|&control| search_control_rect(bar, control).contains(x, y))
        .and_then(SearchControl::activation)
        .or(Some(UiAction::Ignore))
}

fn worktree_modal_click(
    modal: daedalus_ui::layout::Rect,
    scale: f32,
    can_create: bool,
    x: f32,
    y: f32,
) -> UiAction {
    let (cancel, create) = worktree_button_rects(modal, scale);
    if !modal.contains(x, y) || cancel.contains(x, y) {
        UiAction::WorktreeModalCancel
    } else if can_create && create.contains(x, y) {
        UiAction::WorktreeModalConfirm
    } else {
        UiAction::Ignore
    }
}

fn close_modal_click(
    modal: daedalus_ui::layout::Rect,
    state: &daedalus_ui::state::CloseWorkspaceModalState,
    scale: f32,
    x: f32,
    y: f32,
) -> UiAction {
    if !modal.contains(x, y) || close_modal_cancel_rect(modal, scale).contains(x, y) {
        UiAction::CloseModalCancel
    } else if close_modal_confirm_rect(modal, scale).contains(x, y) {
        UiAction::CloseModalConfirm
    } else if state.reviewing_group() {
        use daedalus_ui::state::CloseWorkspaceControl as Control;
        [Control::Previous, Control::Next]
            .into_iter()
            .find(|&control| {
                control.enabled(state, true)
                    && daedalus_ui::layout::overlays::close_modal_control_rect(
                        control, modal, state, scale,
                    )
                    .is_some_and(|rect| rect.contains(x, y))
            })
            .map_or(UiAction::Ignore, Control::action)
    } else if !state.compose_teardown_unavailable
        && close_modal_compose_rect(modal, state, scale).contains(x, y)
    {
        UiAction::CloseModalToggleCompose
    } else if close_modal_worktree_rect(modal, state, scale).is_some_and(|r| r.contains(x, y)) {
        UiAction::CloseModalToggleWorktree
    } else if close_modal_force_rect(modal, state, scale).is_some_and(|r| r.contains(x, y)) {
        UiAction::CloseModalToggleForce
    } else if close_modal_team_worktrees_rect(modal, state, scale).is_some_and(|r| r.contains(x, y))
    {
        UiAction::CloseModalToggleTeamWorktrees
    } else {
        UiAction::Ignore
    }
}

impl DaedalusApp {
    pub(crate) fn record_painted_inbox(&mut self, metrics: ViewportMetrics) {
        let rows = &mut self.pointer.painted_inbox;
        rows.clear();
        if self.state.action_palette.inbox {
            let layout = action_palette_choices_layout(
                metrics.size.width as f32,
                metrics.size.height as f32,
                metrics.scale_factor,
                &self.state,
            );
            for (rect, row) in layout.visible_rows() {
                if let PickerRow::Choice(index) = row
                    && let daedalus_ui::state::GlobalCommand::InboxRow(key) =
                        self.state.action_palette.commands[index]
                {
                    rows.push((rect, key));
                }
            }
        }
    }

    pub(super) fn dispatch_overlay_click(&mut self, metrics: ViewportMetrics) -> bool {
        if self.state.active_overlay() == Some(ActiveOverlay::ActionPalette)
            && self.state.action_palette.inbox
        {
            let (x, y) = self.pointer.position;
            if let Some((_, key)) = self
                .pointer
                .painted_inbox
                .iter()
                .find(|(rect, _)| rect.contains(x, y))
            {
                self.handle_ui_action(UiAction::OpenInboxRow(*key));
                return true;
            }
        }
        let painted_target_is_current = match self.state.active_overlay() {
            Some(ActiveOverlay::Settings) => self.confirm_painted_settings_control(metrics),
            Some(ActiveOverlay::SetupReview) => self.confirm_painted_setup_control(metrics),
            _ => true,
        };
        if !painted_target_is_current {
            self.request_redraw();
            return true;
        }
        let ViewportMetrics {
            size, scale_factor, ..
        } = metrics;
        let was_masked = self.state.action_palette.inbox_password.is_some();
        let click = handle_overlay_click(
            &mut self.state,
            self.pointer.position,
            size.width as f32,
            size.height as f32,
            scale_factor,
        );
        if was_masked && self.state.action_palette.inbox_password.is_none() {
            self.invalidate_input();
        }
        match click {
            Some(OverlayClick::Feedback(control)) => self.activate_feedback(control),
            Some(OverlayClick::Consumed) => {}
            Some(OverlayClick::Redraw) => self.request_redraw(),
            Some(OverlayClick::Setup(action)) => self.handle_setup_action(action),
            Some(OverlayClick::WorkspaceForm(action)) => self.handle_workspace_form(action),
            Some(OverlayClick::Settings(action)) => self.handle_settings_action(action),
            Some(OverlayClick::ConfirmAction) if self.state.action_palette.inbox => {
                self.request_redraw()
            }
            Some(OverlayClick::ConfirmAction) => self.confirm_workspace_action(),
            Some(OverlayClick::Action(action)) => self.handle_ui_action(action),
            None => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_ui::layout::overlays::close_workspace_modal_rect;
    use daedalus_ui::{input::translate_key, state::ConnectionState};
    use winit::keyboard::ModifiersState;

    #[test]
    fn search_clicks_use_the_rendered_control_regions() {
        let bar = Rect::new(20.0, 40.0, 340.0, 63.0);
        assert_eq!(search_click(bar, 10.0, 60.0), None);
        assert_eq!(search_click(bar, 180.0, 54.0), Some(UiAction::Ignore));
        assert_eq!(search_click(bar, 320.0, 56.0), Some(UiAction::SearchSubmit));
        assert_eq!(search_click(bar, 340.0, 56.0), Some(UiAction::SearchCancel));

        assert_eq!(search_click(bar, 48.0, 84.0), Some(UiAction::SearchPrev));
        assert_eq!(search_click(bar, 150.0, 84.0), Some(UiAction::SearchNext));
        assert_eq!(
            search_click(bar, 228.0, 84.0),
            Some(UiAction::SearchToggleCase)
        );
    }

    #[test]
    fn a_modal_consumes_even_clicks_outside_its_controls() {
        let mut state = AppState::new();
        let click = |state: &mut AppState| handle_overlay_click(state, (0., 0.), 900., 600., 1.);
        state.close_modal.open = true;
        state.worktree_modal.open = true;
        assert!(matches!(
            click(&mut state),
            Some(OverlayClick::Action(UiAction::WorktreeModalCancel))
        ));
        state.worktree_modal.open = false;
        assert!(matches!(
            click(&mut state),
            Some(OverlayClick::Action(UiAction::CloseModalCancel))
        ));
        state.picker.open = true;
        assert!(matches!(click(&mut state), Some(OverlayClick::Redraw)));
        assert!(!state.picker.open);
        state.close_modal.open = false;
        assert!(click(&mut state).is_none());
    }

    #[test]
    fn compact_picker_clicks_the_row_with_the_accessible_bounds() {
        let (width, height, scale) = (300., 96., 2.);
        let mut state = AppState::new();
        state.picker.open = true;
        state.picker.selected_index = 3;
        let mut controls = crate::accessibility::TerminalControls::default();
        let tree =
            crate::accessibility::workbench_tree(&state, width, height, scale, &mut controls);
        let (_, selected) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
        let bounds = selected.bounds().expect("painted preset row");
        assert!(bounds.y1 <= f64::from(height) && bounds.x1 <= f64::from(width));
        let target = (
            ((bounds.x0 + bounds.x1) / 2.) as f32,
            ((bounds.y0 + bounds.y1) / 2.) as f32,
        );
        assert!(matches!(
            handle_overlay_click(&mut state, target, width, height, scale),
            Some(OverlayClick::Action(UiAction::PickerAdd))
        ));
        assert_eq!(state.picker.selected_index, 3);
    }

    #[test]
    fn worktree_exact_target_fields_share_pointer_and_accessible_bounds() {
        use daedalus_ui::state::WorktreeControl;
        let mut state = AppState::new();
        state.worktree_modal.open();
        state.daemon_features.worktree_target = true;
        for control in [WorktreeControl::Base, WorktreeControl::Path] {
            state.worktree_modal.focus = control;
            let mut controls = crate::accessibility::TerminalControls::default();
            let tree = crate::accessibility::workbench_tree(&state, 640., 440., 1.5, &mut controls);
            let (_, selected) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
            assert!(selected.supports_action(accesskit::Action::SetValue));
            let bounds = selected.bounds().unwrap();
            let target = (
                ((bounds.x0 + bounds.x1) / 2.) as f32,
                ((bounds.y0 + bounds.y1) / 2.) as f32,
            );
            assert_eq!(
                worktree_click(&state, target, 640., 440., 1.5),
                UiAction::WorktreeFocus(control)
            );
        }
    }

    #[test]
    fn worktree_buttons_share_rendered_targets_and_require_nonblank_input() {
        for (w, h, dpi) in [
            (1200.0, 800.0, 1.0),
            (192.0, 128.0, 1.0),
            (640.0, 224.0, 2.0),
        ] {
            let modal = daedalus_ui::layout::overlays::worktree_modal_rect(w, h, dpi);
            let (cancel, create) = worktree_button_rects(modal, dpi);
            let field = daedalus_ui::layout::overlays::worktree_input_rect(modal, dpi);
            assert!(field.bottom() < cancel.y && cancel.right() < create.x);
            assert!(create.bottom() <= modal.bottom() && create.right() <= modal.right());
            let click = |rect: daedalus_ui::layout::Rect, state: &AppState| {
                worktree_modal_click(
                    modal,
                    dpi,
                    state.can_create_worktree(),
                    rect.x + rect.width * 0.5,
                    rect.y + rect.height * 0.5,
                )
            };
            let mut state = AppState::new();
            state.worktree_modal.open();
            state.worktree_modal.push_text("topic");
            assert_eq!(click(create, &state), UiAction::Ignore);
            state.connection = ConnectionState::Connected;
            assert_eq!(click(create, &state), UiAction::WorktreeModalConfirm);
            state.worktree_modal.start_submission();
            assert_eq!(click(create, &state), UiAction::Ignore);
            assert_eq!(click(cancel, &state), UiAction::WorktreeModalCancel);
            let session = state.worktree_modal.session();
            state
                .worktree_modal
                .finish_submission(session, Some("Branch already exists.".into()));
            assert_eq!(click(field, &state), UiAction::Ignore);
            state.worktree_modal.branch_input = "  ".into();
            assert_eq!(click(create, &state), UiAction::Ignore);
            assert_eq!(
                worktree_modal_click(modal, dpi, false, 0.0, 0.0),
                UiAction::WorktreeModalCancel
            );
        }
    }

    #[test]
    fn compact_close_modal_targets_fit_and_keep_direct_mouse_actions() {
        use winit::keyboard::{Key, NamedKey};
        let mut app_state = AppState::new();
        app_state.close_modal.open = true;
        app_state.close_modal.is_dirty = true;
        app_state.close_modal.is_worktree = true;
        app_state.close_modal.remove_worktree = true;
        let mut state = app_state.close_modal;
        for (width, height, scale) in [
            (320.0, 180.0, 1.0),
            (640.0, 360.0, 2.0),
            (180.0, 120.0, 1.0),
            (1000.0, 720.0, 1.0),
        ] {
            let modal = close_workspace_modal_rect(width, height, scale);
            assert!(modal.right() <= width && modal.bottom() <= height);
            let compose = close_modal_compose_rect(modal, &state, scale);
            let worktree = close_modal_worktree_rect(modal, &state, scale).unwrap();
            let force = close_modal_force_rect(modal, &state, scale).unwrap();
            let cancel = close_modal_cancel_rect(modal, scale);
            let confirm = close_modal_confirm_rect(modal, scale);
            assert!(cancel.height <= 29. * scale);
            if height == 720. {
                assert_eq!(cancel.height, 29.);
            }
            assert_eq!(confirm.height, cancel.height);
            assert!(compose.bottom() <= worktree.y && worktree.bottom() <= force.y);
            assert!(force.bottom() <= cancel.y && cancel.right() < confirm.x);
            for (target, key) in [
                (compose, Key::Character("c".into())),
                (worktree, Key::Character("w".into())),
                (force, Key::Character("f".into())),
                (cancel, Key::Named(NamedKey::Escape)),
            ] {
                assert!(
                    target.width > 0.0 && target.height > 0.0 && target.bottom() <= modal.bottom()
                );
                let keyboard = translate_key(
                    &key,
                    None,
                    ModifiersState::empty(),
                    false,
                    false,
                    true,
                    false,
                    false,
                );
                assert_ne!(keyboard, UiAction::Ignore);
                assert_eq!(
                    close_modal_click(
                        modal,
                        &state,
                        scale,
                        target.x + target.width / 2.0,
                        target.y + target.height / 2.0
                    ),
                    keyboard
                );
            }
            assert!(
                confirm.width > 0.0 && confirm.height > 0.0 && confirm.bottom() <= modal.bottom()
            );
            assert_eq!(
                close_modal_click(
                    modal,
                    &state,
                    scale,
                    confirm.x + confirm.width / 2.0,
                    confirm.y + confirm.height / 2.0
                ),
                UiAction::CloseModalConfirm
            );
            state.toggle_worktree();
            assert_eq!(
                close_modal_click(modal, &state, scale, force.x + 1.0, force.y + 1.0),
                UiAction::Ignore
            );
            state.toggle_worktree();
        }
    }
}
