use super::{Personalization, letter};
use crate::state::GlobalCommand;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use winit::keyboard::{Key, ModifiersState, NamedKey};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binding {
    Workspace(usize),
    Terminal(usize),
    Command(GlobalCommand),
    Consumed,
}

impl Binding {
    fn parse(name: &str) -> Result<Self, String> {
        use GlobalCommand::*;
        let unknown = || format!("Unknown shortcut target {name:?}");
        if let Some((kind, index)) = name.split_once(':') {
            let index = index
                .parse::<usize>()
                .ok()
                .and_then(|i| i.checked_sub(1))
                .ok_or_else(unknown)?;
            return match kind {
                "workspace" => Ok(Self::Workspace(index)),
                "terminal" => Ok(Self::Terminal(index)),
                _ => Err(unknown()),
            };
        }
        Ok(Self::Command(match name {
            "workspace_details" => {
                GlobalCommand::SidebarPanel(crate::sidebar_panel::SidebarPanel::Details)
            }
            "recent_actions" => {
                GlobalCommand::SidebarPanel(crate::sidebar_panel::SidebarPanel::RecentActions)
            }
            "inbox" => AgentInbox,
            "agent_board" => AgentBoard,
            "new_workspace" => NewWorkspace,
            "new_worktree" => NewWorktree,
            "settings" => WorkspaceSettings,
            "workspace_actions" => WorkspaceActions,
            "activity" => WorkspaceActivity,
            "recovery" => Recovery,
            "files" => Files,
            "changes" => Changes,
            "sessions" => WorkspaceSessions,
            "add_terminal" => AddTerminal,
            "next_workspace" => NextWorkspace,
            "previous_workspace" => PreviousWorkspace,
            "start_workspace" => StartWorkspace,
            "stop_workspace" => StopWorkspace,
            "sidebar" => ToggleWorkspaceSidebar,
            "zoom" => ToggleTerminalLayout,
            "machines" => Machines,
            "reload" => ReloadPersonalization,
            "resize_splits" => ResizeTerminalSplits,
            "find" => SearchTerminal,
            "close_terminal" => CloseTerminal,
            "tests" => RunTests,
            _ => return Err(unknown()),
        }))
    }
}

#[derive(Default, Debug, Clone, PartialEq)]
pub(super) struct Bindings {
    direct: BTreeMap<char, Binding>,
    chords: BTreeMap<(char, char), Binding>,
}

impl Bindings {
    pub(super) fn parse(
        entries: BTreeMap<String, String>,
        owners: &BTreeMap<char, &str>,
    ) -> Result<Self, String> {
        let mut bindings = Self::default();
        for (sequence, target) in entries {
            let mut keys = sequence.split_whitespace();
            let first = letter(keys.next().unwrap_or_default())?;
            if let Some(name) = owners.get(&first) {
                return Err(format!("Shortcut {sequence:?} conflicts with {name}"));
            }
            let target = Binding::parse(&target)?;
            let conflict = if let Some(second) = keys.next() {
                let Some(second) = suffix(second).filter(|_| keys.next().is_none()) else {
                    return Err(format!(
                        "Expected one letter or digit after prefix in {sequence:?}"
                    ));
                };
                bindings.direct.contains_key(&first)
                    || bindings.chords.insert((first, second), target).is_some()
            } else {
                bindings.is_prefix(first) || bindings.direct.insert(first, target).is_some()
            };
            if conflict {
                return Err(format!("Conflicting shortcut or prefix {sequence:?}"));
            }
        }
        Ok(bindings)
    }

    fn is_prefix(&self, key: char) -> bool {
        self.chords
            .range((key, char::MIN)..=(key, char::MAX))
            .next()
            .is_some()
    }
}

fn suffix(text: &str) -> Option<char> {
    match text.as_bytes() {
        [c] if c.is_ascii_alphanumeric() => Some(c.to_ascii_lowercase() as char),
        _ => None,
    }
}

#[derive(Default)]
pub struct ChordState(Option<(char, Instant)>);

impl ChordState {
    /// Mismatches and expired suffixes fall through to ordinary keyboard routing.
    pub fn press(
        &mut self,
        prefs: &Personalization,
        key: &Key,
        mods: ModifiersState,
        macos: bool,
        now: Instant,
    ) -> Option<Binding> {
        let primary = if macos {
            ModifiersState::SUPER
        } else {
            ModifiersState::CONTROL
        };
        if let Some((prefix, deadline)) = self.0.take().filter(|(_, deadline)| now < *deadline) {
            match key {
                Key::Named(NamedKey::Control | NamedKey::Super | NamedKey::Shift) => {
                    self.0 = Some((prefix, deadline));
                    return None;
                }
                Key::Named(NamedKey::Escape) => return Some(Binding::Consumed),
                Key::Character(text) if mods.is_empty() => {
                    return prefs.extra.chords.get(&(prefix, suffix(text)?)).copied();
                }
                _ => {}
            }
        }
        let Key::Character(text) = key else {
            return None;
        };
        if mods != primary | ModifiersState::SHIFT {
            return None;
        }
        let first = suffix(text)?;
        if prefs.extra.is_prefix(first) {
            self.0 = Some((first, now + Duration::from_secs(1)));
            return Some(Binding::Consumed);
        }
        prefs.extra.direct.get(&first).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::UiConfig;

    #[test]
    fn ambiguous_sequences_and_unregistered_targets_reject_the_whole_draft() {
        let mut prefs = Personalization::default();
        prefs
            .reload("[personalization.bindings]\n'i 2'='workspace:2'")
            .unwrap();
        let before = prefs.clone();
        for bad in [
            "'z 1'='workspace:1'",
            "'g 1'='workspace:1'",
            "i='files'\n'I 1'='workspace:1'",
            "'i 1'='files'\n'I  1'='changes'",
            "'i 1 2'='files'",
            "'i 1'='terminal:0'",
            "'i 1'='workspace:-1'",
            "i='run arbitrary text'",
        ] {
            assert!(
                prefs
                    .reload(&format!("[personalization.bindings]\n{bad}"))
                    .is_err()
            );
            assert_eq!(prefs, before);
        }
        assert!(
            prefs
                .reload("[personalization.keys]\nzoom='i'\n[personalization.bindings]\ni='files'")
                .is_err()
        );
    }

    #[test]
    fn chords_require_a_modified_prefix_and_an_unmodified_timely_suffix() {
        let prefs = UiConfig::parse(
            "[personalization.bindings]\n'i 2'='workspace:2'\n'i t'='terminal:3'\nm='files'",
        )
        .unwrap()
        .personalization;
        let mut chord = ChordState::default();
        let now = Instant::now();
        for (macos, primary) in [
            (true, ModifiersState::SUPER),
            (false, ModifiersState::CONTROL),
        ] {
            let mods = primary | ModifiersState::SHIFT;
            let none = ModifiersState::empty();
            let mut press = |text: &str, mods, later| {
                chord.press(
                    &prefs,
                    &Key::Character(text.into()),
                    mods,
                    macos,
                    now + Duration::from_millis(later),
                )
            };
            assert_eq!(press("i", none, 0), None);
            assert_eq!(press("2", none, 0), None);
            assert_eq!(
                press("m", mods, 0),
                Some(Binding::Command(GlobalCommand::Files))
            );
            for (key, elapsed, result) in [
                ("2", 500, Some(Binding::Workspace(1))),
                ("t", 999, Some(Binding::Terminal(2))),
                ("2", 1000, None),
                ("x", 10, None),
            ] {
                assert_eq!(press("I", mods, 0), Some(Binding::Consumed));
                assert_eq!(press(key, none, elapsed), result);
                assert_eq!(press("t", none, elapsed), None);
            }
        }
    }
}
