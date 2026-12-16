use super::{StopWorkspaceAction, TerminalCloseAction, UiAction, is_primary_shift_char};
use crate::state::ActiveOverlay;
pub use crate::text_edit::filter_modal_text;
use winit::keyboard::{Key, ModifiersState, NamedKey};

pub(super) fn translate(
    overlay: ActiveOverlay,
    key: &Key,
    text: Option<&str>,
    mods: ModifiersState,
    is_macos: bool,
) -> UiAction {
    match overlay {
        ActiveOverlay::Feedback => UiAction::Ignore,
        ActiveOverlay::AgentPicker => translate_picker_key(key, mods, is_macos),
        ActiveOverlay::Worktree => translate_worktree_modal_key(key, text, mods, is_macos),
        ActiveOverlay::ReleaseNotes => match key {
            Key::Named(NamedKey::Escape | NamedKey::Enter) => UiAction::ReleaseNotes(None),
            Key::Named(NamedKey::Space)
                if !mods.control_key() && !mods.alt_key() && !mods.super_key() =>
            {
                UiAction::ReleaseNotes(None)
            }
            Key::Named(NamedKey::ArrowUp) => UiAction::ReleaseNotes(Some(-1)),
            Key::Named(NamedKey::ArrowDown) => UiAction::ReleaseNotes(Some(1)),
            Key::Named(NamedKey::PageUp) => UiAction::ReleaseNotes(Some(-6)),
            Key::Named(NamedKey::PageDown) => UiAction::ReleaseNotes(Some(6)),
            Key::Named(NamedKey::Home) => UiAction::ReleaseNotes(Some(isize::MIN)),
            Key::Named(NamedKey::End) => UiAction::ReleaseNotes(Some(isize::MAX)),
            _ => UiAction::Ignore,
        },
        ActiveOverlay::LocalAction => match key {
            Key::Named(NamedKey::Escape) => UiAction::DecideLocalAction(false),
            Key::Named(NamedKey::Enter) if mods.control_key() && !mods.alt_key() => {
                UiAction::DecideLocalAction(true)
            }
            _ if mods.control_key() || mods.alt_key() || mods.super_key() => UiAction::Ignore,
            Key::Named(NamedKey::Tab) => UiAction::FocusLocalAction(None),
            Key::Named(NamedKey::ArrowLeft) => UiAction::FocusLocalAction(Some(false)),
            Key::Named(NamedKey::ArrowRight) => UiAction::FocusLocalAction(Some(true)),
            Key::Named(NamedKey::ArrowUp) => UiAction::ScrollLocalAction(-1),
            Key::Named(NamedKey::ArrowDown) => UiAction::ScrollLocalAction(1),
            Key::Named(NamedKey::PageUp) => UiAction::ScrollLocalAction(-6),
            Key::Named(NamedKey::PageDown) => UiAction::ScrollLocalAction(6),
            Key::Named(NamedKey::Home) => UiAction::ScrollLocalAction(isize::MIN),
            Key::Named(NamedKey::End) => UiAction::ScrollLocalAction(isize::MAX),
            Key::Named(NamedKey::Enter | NamedKey::Space) => UiAction::ActivateLocalAction,
            _ => UiAction::Ignore,
        },
        ActiveOverlay::CloseWorkspace => translate_close_modal_key(key, mods),
        ActiveOverlay::CloseTerminal => {
            let action = match key {
                Key::Named(NamedKey::Escape) => TerminalCloseAction::Cancel,
                Key::Named(NamedKey::Tab) => TerminalCloseAction::CycleFocus,
                Key::Named(NamedKey::ArrowLeft) => TerminalCloseAction::Focus(false),
                Key::Named(NamedKey::ArrowRight) => TerminalCloseAction::Focus(true),
                Key::Named(NamedKey::Enter | NamedKey::Space) => TerminalCloseAction::Activate,
                _ => return UiAction::Ignore,
            };
            if mods.control_key() || mods.alt_key() || mods.super_key() {
                UiAction::Ignore
            } else {
                UiAction::TerminalClose(action)
            }
        }
        ActiveOverlay::StopWorkspace => {
            let action = match key {
                Key::Named(NamedKey::Escape) => StopWorkspaceAction::Cancel,
                Key::Named(NamedKey::Tab) => StopWorkspaceAction::CycleFocus,
                Key::Named(NamedKey::ArrowLeft) => StopWorkspaceAction::Focus(false),
                Key::Named(NamedKey::ArrowRight) => StopWorkspaceAction::Focus(true),
                Key::Named(NamedKey::Enter | NamedKey::Space) => StopWorkspaceAction::Activate,
                _ => return UiAction::Ignore,
            };
            if mods.control_key() || mods.alt_key() || mods.super_key() {
                UiAction::Ignore
            } else {
                UiAction::WorkspaceStop(action)
            }
        }
        ActiveOverlay::Search => translate_search_key(key, text, mods, is_macos),
        ActiveOverlay::ActionPalette => {
            if mods.control_key()
                && !mods.alt_key()
                && !mods.super_key()
                && let Key::Character(ch) = key
            {
                if ch.eq_ignore_ascii_case("p") {
                    return UiAction::PinInbox;
                }
                if ch.eq_ignore_ascii_case("r") {
                    return UiAction::ReadInbox;
                }
            }
            let command = translate_palette_key(key, mods, is_macos);
            if command != UiAction::Ignore
                || mods.control_key()
                || mods.alt_key()
                || mods.super_key()
            {
                return command;
            }
            match key {
                Key::Named(NamedKey::Tab) => UiAction::CommandPaletteCycleFocus,
                Key::Named(NamedKey::Backspace) => UiAction::CommandPaletteBackspace,
                Key::Named(NamedKey::Space) => UiAction::CommandPaletteText(" ".into()),
                Key::Named(_) => UiAction::Ignore,
                _ => text
                    .or_else(|| key.to_text())
                    .and_then(|text| filter_modal_text(text, true))
                    .map_or(UiAction::Ignore, UiAction::CommandPaletteText),
            }
        }
        ActiveOverlay::FailureRecipients
        | ActiveOverlay::SetupReview
        | ActiveOverlay::WorkspaceForm
        | ActiveOverlay::Settings => UiAction::Ignore,
    }
}

fn is_search_toggle_chord(key: &Key, mods: ModifiersState, is_macos: bool) -> bool {
    let Key::Character(ch) = key else {
        return false;
    };
    if !ch.eq_ignore_ascii_case("f") || mods.alt_key() {
        return false;
    }
    if is_macos {
        mods.super_key() && !mods.control_key()
    } else {
        mods.control_key() && mods.shift_key() && !mods.super_key()
    }
}

pub(super) fn translate_palette_key(key: &Key, mods: ModifiersState, is_macos: bool) -> UiAction {
    if is_primary_shift_char(key, mods, "a", is_macos) {
        return UiAction::ToggleActionPalette;
    }
    match key {
        Key::Named(NamedKey::ArrowUp) => UiAction::ActionPaletteUp,
        Key::Named(NamedKey::ArrowDown) => UiAction::ActionPaletteDown,
        Key::Named(NamedKey::Home) if mods.is_empty() => {
            UiAction::ActionPaletteBoundary { end: false }
        }
        Key::Named(NamedKey::End) if mods.is_empty() => {
            UiAction::ActionPaletteBoundary { end: true }
        }
        Key::Named(NamedKey::Enter) => UiAction::ActionPaletteConfirm,
        Key::Named(NamedKey::Escape) => UiAction::ActionPaletteCancel,
        _ => UiAction::Ignore,
    }
}

fn translate_picker_key(key: &Key, mods: ModifiersState, is_macos: bool) -> UiAction {
    if is_primary_shift_char(key, mods, "p", is_macos) {
        return UiAction::ToggleAgentPicker;
    }

    match key {
        Key::Named(NamedKey::ArrowUp) => UiAction::PickerUp,
        Key::Named(NamedKey::ArrowDown) => UiAction::PickerDown,
        Key::Named(NamedKey::Enter) if mods.shift_key() => UiAction::PickerConfirm,
        Key::Named(NamedKey::Enter) => UiAction::PickerAdd,
        Key::Named(NamedKey::Escape) => UiAction::PickerCancel,
        Key::Character(ch) if !mods.control_key() && !mods.alt_key() && !mods.super_key() => {
            if ch.eq_ignore_ascii_case("k") {
                UiAction::PickerUp
            } else if ch.eq_ignore_ascii_case("j") {
                UiAction::PickerDown
            } else {
                UiAction::Ignore
            }
        }
        _ => UiAction::Ignore,
    }
}

fn translate_worktree_modal_key(
    key: &Key,
    text: Option<&str>,
    mods: ModifiersState,
    is_macos: bool,
) -> UiAction {
    if is_primary_shift_char(key, mods, "w", is_macos) {
        return UiAction::ToggleWorktreeModal;
    }

    if mods.control_key() || mods.alt_key() || mods.super_key() {
        return UiAction::Ignore;
    }

    match key {
        Key::Named(NamedKey::Enter) if mods.shift_key() => UiAction::WorktreeOpenExisting,
        Key::Named(NamedKey::Enter) => UiAction::WorktreeActivateFocus,
        Key::Named(NamedKey::Tab) => UiAction::WorktreeCycleFocus(mods.shift_key()),
        Key::Named(NamedKey::ArrowLeft) => UiAction::WorktreeMoveBranch(-1),
        Key::Named(NamedKey::ArrowRight) => UiAction::WorktreeMoveBranch(1),
        Key::Named(NamedKey::ArrowUp) => UiAction::WorktreeCycle(-1),
        Key::Named(NamedKey::ArrowDown) => UiAction::WorktreeCycle(1),
        Key::Named(NamedKey::F5) => UiAction::WorktreeRefresh,
        Key::Named(NamedKey::Escape) => UiAction::WorktreeModalCancel,
        Key::Named(NamedKey::Backspace) => UiAction::WorktreeModalBackspace,
        Key::Named(_) => UiAction::Ignore,
        _ => {
            let candidate = text.filter(|t| !t.is_empty()).or(match key {
                Key::Character(ch) => Some(ch.as_str()),
                _ => None,
            });
            match candidate.and_then(|raw| filter_modal_text(raw, false)) {
                Some(cleaned) => UiAction::WorktreeModalText(cleaned),
                None => UiAction::Ignore,
            }
        }
    }
}

fn translate_close_modal_key(key: &Key, mods: ModifiersState) -> UiAction {
    if mods.control_key() || mods.alt_key() || mods.super_key() {
        return UiAction::Ignore;
    }
    match key {
        Key::Named(NamedKey::ArrowLeft | NamedKey::PageUp) => UiAction::CloseModalMember(false),
        Key::Named(NamedKey::ArrowRight | NamedKey::PageDown) => UiAction::CloseModalMember(true),
        Key::Named(NamedKey::Tab) => UiAction::CloseModalCycleFocus(mods.shift_key()),
        Key::Named(NamedKey::Enter | NamedKey::Space) => UiAction::CloseModalActivate,
        Key::Character(ch) if ch == " " => UiAction::CloseModalActivate,
        Key::Named(NamedKey::Escape) => UiAction::CloseModalCancel,
        Key::Character(ch) => {
            if ch.eq_ignore_ascii_case("c") {
                UiAction::CloseModalToggleCompose
            } else if ch.eq_ignore_ascii_case("w") {
                UiAction::CloseModalToggleWorktree
            } else if ch.eq_ignore_ascii_case("f") {
                UiAction::CloseModalToggleForce
            } else {
                UiAction::Ignore
            }
        }
        _ => UiAction::Ignore,
    }
}

pub(super) fn translate_search_key(
    key: &Key,
    text: Option<&str>,
    mods: ModifiersState,
    is_macos: bool,
) -> UiAction {
    if is_search_toggle_chord(key, mods, is_macos) {
        return UiAction::ToggleSearch;
    }

    let primary = if is_macos {
        ModifiersState::SUPER
    } else {
        ModifiersState::CONTROL
    };
    if mods.difference(ModifiersState::SHIFT) == primary
        && let Key::Character(ch) = key
    {
        if ch.eq_ignore_ascii_case("v") {
            return UiAction::PasteSearchQuery;
        }
        if ch.eq_ignore_ascii_case("c") {
            return UiAction::CopySearchQuery;
        }
        if ch.eq_ignore_ascii_case("x") {
            return UiAction::CutSearchQuery;
        }
    }

    if mods == primary && matches!(key, Key::Character(ch) if ch.eq_ignore_ascii_case("a")) {
        return UiAction::SearchSelectAll;
    }

    if mods.control_key() || mods.alt_key() || mods.super_key() {
        return UiAction::Ignore;
    }

    match key {
        Key::Named(NamedKey::Escape) => UiAction::SearchCancel,
        Key::Named(NamedKey::Tab) => UiAction::SearchCycleControl(mods.shift_key()),
        Key::Named(NamedKey::F4) => UiAction::SearchToggleCase,
        Key::Named(NamedKey::Enter) => {
            if mods.shift_key() {
                UiAction::SearchPrev
            } else {
                UiAction::SearchNext
            }
        }
        Key::Named(NamedKey::Delete) => UiAction::SearchDelete,
        Key::Named(NamedKey::ArrowLeft) => {
            UiAction::SearchMove(super::SearchMove::Left, mods.shift_key())
        }
        Key::Named(NamedKey::ArrowRight) => {
            UiAction::SearchMove(super::SearchMove::Right, mods.shift_key())
        }
        Key::Named(NamedKey::Home) => {
            UiAction::SearchMove(super::SearchMove::Home, mods.shift_key())
        }
        Key::Named(NamedKey::End) => UiAction::SearchMove(super::SearchMove::End, mods.shift_key()),
        Key::Named(NamedKey::Backspace) => UiAction::SearchBackspace,
        Key::Named(NamedKey::Space) => UiAction::SearchText(" ".to_string()),
        Key::Named(_) => UiAction::Ignore,
        _ => {
            let candidate = text.filter(|t| !t.is_empty()).or(match key {
                Key::Character(ch) => Some(ch.as_str()),
                _ => None,
            });
            match candidate.and_then(|raw| filter_modal_text(raw, true)) {
                Some(cleaned) => UiAction::SearchText(cleaned),
                None => UiAction::Ignore,
            }
        }
    }
}
