use super::{Control, Page, SettingsAction, SettingsDialog};
use crate::agent_preset::AgentPreset;
use crate::config::{DEFAULT_FONT_SIZE, MAX_FONT_SIZE, MIN_FONT_SIZE};
use crate::sidebar_panel::SidebarPanel;
use crate::theme::{ThemeName, ThemePreference};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AlertControl {
    Desktop,
    Terminal,
    Delay,
    Placement,
    SelectSound,
    Preview,
    ClearSound,
}

#[derive(Clone, Debug)]
pub struct ProfilePreferences {
    pub theme: ThemePreference,
    pub agent: AgentPreset,
    pub agent_override: Option<AgentPreset>,
    pub font_size: String,
    pub worktree_parent: Option<std::path::PathBuf>,
    pub worktree_preview: bool,
    pub alerts: crate::config::AlertPreferences,
    pub desktop_enabled: bool,
    pub sidebar_panels: [bool; 2],
}

impl Default for ProfilePreferences {
    fn default() -> Self {
        Self {
            theme: ThemePreference::default(),
            agent: AgentPreset::Shell,
            agent_override: None,
            font_size: DEFAULT_FONT_SIZE.to_string(),
            worktree_parent: None,
            worktree_preview: false,
            alerts: Default::default(),
            desktop_enabled: false,
            sidebar_panels: [false; 2],
        }
    }
}

pub(super) fn preference_theme_choices() -> impl Iterator<Item = Control> {
    std::iter::once(ThemePreference::System)
        .chain(ThemeName::ALL.into_iter().map(ThemePreference::Preset))
        .map(Control::ChoosePreferenceTheme)
}

fn agent_name(preset: AgentPreset) -> &'static str {
    preset.display_name()
}

impl SettingsDialog {
    pub fn set_profile_preferences(&mut self, preferences: ProfilePreferences) {
        self.profile_preferences = preferences;
    }

    pub fn sync_alerts(&mut self, config: &crate::config::UiConfig) {
        self.profile_preferences.alerts.clone_from(&config.alerts);
        self.profile_preferences.desktop_enabled = config.desktop_enabled();
    }

    /// Mirror a theme the app applied and saved, so the preferences page shows it.
    pub fn sync_theme(&mut self, theme: ThemePreference) {
        self.profile_preferences.theme = theme;
    }

    /// Mirror the saved default agent, so the preferences page shows it.
    pub fn sync_default_agent(&mut self, agent: AgentPreset) {
        self.profile_preferences.agent = agent;
    }

    /// Mirror the terminal font size the app applied, so the preferences field shows it.
    pub fn sync_font_size(&mut self, size: f32) {
        self.profile_preferences.font_size = size.to_string();
    }

    /// Mirror whether a sidebar panel opens by default, so the preferences page shows it.
    pub fn sync_sidebar_panel(&mut self, panel: SidebarPanel, open: bool) {
        self.profile_preferences.sidebar_panels[panel.index()] = open;
    }

    pub fn sync_worktree_parent(&mut self, parent: Option<std::path::PathBuf>) {
        self.profile_preferences.worktree_parent = parent;
        if self.focus == Control::ResetWorktreeParent
            && self.profile_preferences.worktree_parent.is_none()
        {
            self.set_focus(if self.profile_preferences.worktree_preview {
                Control::ChooseWorktreeParent
            } else {
                Control::PreferenceTheme
            });
        }
    }

    pub fn review_controls(&mut self, preview: crate::view_preferences::ControlsChange) {
        if !self.open || !self.is_preferences_page() {
            return;
        }
        let mut lines = vec![
            if preview.restoring {
                "Restore the original profile from backup?"
            } else {
                "Reset these controls to their defaults?"
            }
            .into(),
            "Terminals and panel commands stay in place.".into(),
        ];
        if preview.invalid_bindings {
            lines.push("Restoring invalid controls keeps safe defaults active.".into());
        }
        for (label, values) in [("Shortcut", &preview.keys), ("Layout", &preview.layouts)] {
            for value in values {
                let name: String = value.chars().filter(|c| !c.is_control()).take(96).collect();
                lines.push(format!("{label} · {name}"));
            }
        }
        self.revision = self.revision.wrapping_add(1);
        self.controls_review = Some((preview, lines));
        self.error = None;
        self.first_row = 0;
        self.set_focus(Control::CancelControls);
    }

    pub fn begin_local_preferences(&mut self) {
        self.begin(Vec::new());
        self.local_preferences_only = true;
        self.page = Page::Preferences;
        self.focus = Control::PreferenceTheme;
    }

    pub fn is_local_preferences(&self) -> bool {
        self.open && self.local_preferences_only
    }

    pub fn is_preferences_page(&self) -> bool {
        self.page == Page::Preferences
    }

    pub(super) fn preference_rows(&self, pages: Vec<Control>) -> Vec<Vec<Control>> {
        if let Some((_, lines)) = &self.controls_review {
            let mut rows = vec![vec![Control::CancelControls]];
            rows.extend((0..lines.len()).map(|i| vec![Control::ControlsDetail(i)]));
            rows.push(vec![Control::ConfirmControls]);
            return rows;
        }
        let mut rows = vec![pages];
        for trigger in [Control::PreferenceTheme, Control::PreferenceAgent] {
            rows.push(vec![trigger]);
            self.append_picker_options(&mut rows, trigger);
        }
        rows.extend([
            vec![Control::PreferenceFont],
            vec![Control::PreferenceSidebarPanel(SidebarPanel::Details)],
            vec![Control::PreferenceSidebarPanel(SidebarPanel::RecentActions)],
        ]);
        if self.profile_preferences.worktree_preview {
            rows.push(vec![Control::ChooseWorktreeParent]);
        }
        if self.profile_preferences.worktree_parent.is_some() {
            rows.push(vec![Control::ResetWorktreeParent]);
        }
        rows.extend([
            vec![Control::AlertPreference(AlertControl::Desktop)],
            vec![Control::AlertPreference(AlertControl::Terminal)],
            vec![Control::AlertPreference(AlertControl::Delay)],
            vec![Control::AlertPreference(AlertControl::Placement)],
            vec![Control::AlertPreference(AlertControl::SelectSound)],
        ]);
        if self.profile_preferences.alerts.sound.is_some() {
            rows.push(vec![
                Control::AlertPreference(AlertControl::Preview),
                Control::AlertPreference(AlertControl::ClearSound),
            ]);
        }
        rows.push(vec![Control::ResetControls, Control::RestoreControls]);
        rows.push(vec![Control::ApplyPreferenceFont]);
        rows
    }

    pub(super) fn preference_label(&self, control: Control) -> Option<String> {
        let prefs = &self.profile_preferences;
        Some(match control {
            Control::PreferencesPage => "Preferences".into(),
            Control::PreferenceTheme => format!("Theme · {}", prefs.theme.label()),
            Control::ChoosePreferenceTheme(theme) => theme.label().into(),
            Control::PreferenceAgent => format!(
                "Default agent for new workspaces · {}",
                agent_name(prefs.agent)
            ),
            Control::ChoosePreferenceAgent(preset) => agent_name(preset).into(),
            Control::AlertPreference(control) => match control {
                AlertControl::Desktop => "Desktop alerts · OS controls placement".into(),
                AlertControl::Terminal => "Also notify the launching terminal".into(),
                AlertControl::Delay if prefs.alerts.delay_seconds == 0 => {
                    "External alerts · Immediate".into()
                }
                AlertControl::Delay => {
                    format!("External alerts · After {} s", prefs.alerts.delay_seconds)
                }
                AlertControl::Placement if prefs.alerts.top => "Inbox banner · Top right".into(),
                AlertControl::Placement => "Inbox banner · Bottom right".into(),
                AlertControl::SelectSound => match prefs
                    .alerts
                    .sound
                    .as_ref()
                    .and_then(|path| path.file_name())
                {
                    Some(name) => format!("Alert sound · {}", name.to_string_lossy()),
                    None => "Choose alert sound (WAV)…".into(),
                },
                AlertControl::Preview => "Preview sound".into(),
                AlertControl::ClearSound => "Remove sound".into(),
            },
            Control::PreferenceFont => format!("Terminal font size   {}", prefs.font_size),
            Control::ApplyPreferenceFont => "Apply font size".into(),
            Control::ChooseWorktreeParent => format!(
                "Choose worktree folder · {}",
                prefs.worktree_parent.as_ref().map_or_else(
                    || "Daemon default".into(),
                    |path| path.display().to_string()
                )
            ),
            Control::ControlsDetail(index) => self.controls_review.as_ref()?.1.get(index)?.clone(),
            Control::CancelControls => "Cancel and return to Preferences".into(),
            Control::ConfirmControls => {
                if self.controls_review.as_ref()?.0.restoring {
                    "Restore keys and layouts from backup".into()
                } else {
                    "Back up profile and reset keys and layouts".into()
                }
            }
            Control::ResetControls => "Reset keys and layouts…".into(),
            Control::RestoreControls => "Restore backup…".into(),
            Control::ResetWorktreeParent => "Use the default folder for new worktrees".into(),
            Control::PreferenceSidebarPanel(panel) => panel.default_label().into(),
            _ => return None,
        })
    }

    pub(super) fn preference_control(&mut self, control: Control) -> SettingsAction {
        match control {
            Control::PreferenceTheme | Control::PreferenceAgent => {
                self.toggle_picker(control);
            }
            Control::ChoosePreferenceTheme(theme) => {
                self.finish_picker_choice(Control::PreferenceTheme);
                return SettingsAction::SetPreferenceTheme(theme);
            }
            Control::ChoosePreferenceAgent(preset) => {
                self.finish_picker_choice(Control::PreferenceAgent);
                self.first_row = 0;
                return SettingsAction::SetPreferenceAgent(preset);
            }
            Control::AlertPreference(control) => return SettingsAction::AlertPreference(control),
            Control::ApplyPreferenceFont => {
                let size = self.profile_preferences.font_size.trim().parse::<f32>();
                if let Ok(size) = size
                    && (MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(&size)
                {
                    return SettingsAction::SetPreferenceFont(size);
                }
                self.error = Some("Enter a font size from 8 to 32 px.".into());
                self.invalid_field = Some(Control::PreferenceFont);
                self.set_focus(Control::PreferenceFont);
            }
            Control::ChooseWorktreeParent => return SettingsAction::ChooseWorktreeParent,
            Control::CancelControls | Control::ConfirmControls => {
                if let Some((preview, _)) = self.controls_review.take() {
                    self.revision = self.revision.wrapping_add(1);
                    self.first_row = 0;
                    self.set_focus(if preview.restoring {
                        Control::RestoreControls
                    } else {
                        Control::ResetControls
                    });
                    if control == Control::ConfirmControls {
                        return SettingsAction::ApplyControls(preview);
                    }
                }
            }
            Control::ResetControls => return SettingsAction::ResetControls,
            Control::RestoreControls => return SettingsAction::RestoreControls,
            Control::ResetWorktreeParent => return SettingsAction::ResetWorktreeParent,
            Control::PreferenceSidebarPanel(panel) => {
                return SettingsAction::SetSidebarPanelDefault(
                    panel,
                    !self.profile_preferences.sidebar_panels[panel.index()],
                );
            }
            _ => {}
        }
        SettingsAction::None
    }
}
