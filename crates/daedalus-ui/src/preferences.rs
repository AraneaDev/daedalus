use super::DaedalusApp;
use daedalus_ui::state::AgentPreset;
use daedalus_ui::theme::{Theme, ThemeName, ThemePreference};
use daedalus_ui::view_preferences::WorkspaceViewPreferences;

#[cfg(target_os = "linux")]
pub(super) mod portal;

impl DaedalusApp {
    pub(super) fn save_workspace_view(&self, edit: impl FnOnce(&mut WorkspaceViewPreferences)) {
        let Some(workspace) = self.state.active_workspace_id else {
            return;
        };
        let mut view = self.preferences.workspace(workspace);
        edit(&mut view);
        if let Err(error) = self.preferences.save_workspace(workspace, &view) {
            tracing::warn!(%error, "Could not save workspace view preferences");
        }
    }

    pub(super) fn toggle_standard_theme(&mut self) {
        self.set_theme_preference(ThemePreference::Preset(
            self.ui_config.theme.standard_toggle_target(),
        ));
    }

    pub(super) fn set_theme_preference(&mut self, preference: ThemePreference) {
        self.theme_preference = preference;
        self.state.settings.sync_theme(preference);
        self.apply_theme(preference.resolve(self.system_theme));
        if let Err(error) = self.preferences.save_theme(preference) {
            self.state.settings.show_error(format!(
                "Theme changed for this session. Could not save it: {error}"
            ));
        }
    }

    pub(super) fn follow_system_theme(&mut self, system: Option<winit::window::Theme>) {
        self.system_theme = system;
        if self.theme_preference == ThemePreference::System {
            self.apply_theme(self.theme_preference.resolve(system));
        }
    }

    pub(super) fn initialize_preferences_dialog(&mut self) {
        let preferences = daedalus_ui::settings::ProfilePreferences {
            theme: self.theme_preference,
            agent: self.ui_config.default_agent,
            agent_override: self.default_agent_override,
            font_size: self.ui_config.font_size.to_string(),
            worktree_parent: self.preferences.worktree_parent(),
            worktree_preview: self.state.daemon_features.worktree_preview,
            alerts: self.ui_config.alerts.clone(),
            desktop_enabled: self.ui_config.desktop_enabled(),
            sidebar_panels: daedalus_ui::sidebar_content::SidebarPanel::ALL
                .map(|panel| self.preferences.sidebar_panel_default(panel)),
        };
        self.state.settings.set_profile_preferences(preferences);
    }

    pub(super) fn set_worktree_parent(&mut self, parent: Option<&std::path::Path>) {
        if let Err(error) = self.preferences.save_worktree_parent(parent) {
            self.state
                .settings
                .show_error(format!("Could not save worktree folder · {error}"));
        } else {
            self.state
                .settings
                .sync_worktree_parent(parent.map(std::path::Path::to_path_buf));
        }
        self.request_redraw();
    }

    pub(super) fn set_default_agent_preference(&mut self, preset: AgentPreset) {
        self.ui_config.default_agent = preset;
        self.config.default_agent = self.default_agent_override.unwrap_or(preset);
        if let Ok(mut default_agent) = self.bridge_default_agent.lock() {
            *default_agent = self.config.default_agent;
        }
        self.state.settings.sync_default_agent(preset);
        if let Err(error) = self.preferences.save_default_agent(preset) {
            self.state
                .settings
                .show_error(format!("Could not save the default agent: {error}"));
        }
    }

    pub(super) fn set_terminal_font_preference(&mut self, size: f32) {
        self.ui_config.font_size = size;
        self.state.settings.sync_font_size(size);
        self.set_font_size(self.ui_config.terminal_style(self.state.zoomed()).size);
        if let Err(error) = self.preferences.save_terminal_font_size(size) {
            self.state
                .settings
                .show_error(format!("Could not save the terminal font size: {error}"));
        }
    }

    pub(super) fn set_sidebar_panel_default(
        &mut self,
        panel: daedalus_ui::sidebar_content::SidebarPanel,
        open: bool,
    ) {
        self.state.settings.sync_sidebar_panel(panel, open);
        self.state.sidebar.panels[panel.index()] = open;
        if let Err(error) = self.preferences.save_sidebar_panel_default(panel, open) {
            self.state
                .settings
                .show_error(format!("Could not save the sidebar preference: {error}"));
        }
    }

    pub(super) fn reload_personalization(&mut self) {
        self.read_personalization(true);
    }

    pub(super) fn read_personalization(&mut self, manual: bool) {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let contents = match std::fs::read_to_string(&self.machines.profile) {
            Ok(contents) => contents,
            Err(error) => {
                if manual {
                    self.show_toast(format!("Could not reload personalization: {error}"), true);
                }
                return;
            }
        };
        let mut hash = DefaultHasher::new();
        contents.hash(&mut hash);
        let fingerprint = hash.finish();
        if self.personalization_hash.replace(fingerprint) == Some(fingerprint) && !manual {
            return;
        }
        let mut next = match daedalus_ui::config::UiConfig::parse_for_reload(&contents) {
            Ok(config) => config,
            Err(error) => {
                self.show_toast(format!("Could not reload personalization: {error}"), true);
                return;
            }
        };
        let size = self
            .preferences
            .terminal_font_size()
            .unwrap_or(next.font_size);
        if self.ui_config.labels != next.labels {
            self.state.labels = next.labels.clone();
            self.ui_config.labels = next.labels.clone();
            self.request_redraw();
        }
        if self.ui_config.personalization != next.personalization
            || self.ui_config.font_family != next.font_family
            || self.ui_config.font_size != size
        {
            let zoomed = self.state.zoomed();
            next.font_size = size;
            let style_changed =
                self.ui_config.terminal_style(zoomed) != next.terminal_style(zoomed);
            self.chord = Default::default();
            self.ui_config.personalization = next.personalization;
            self.ui_config.font_family = next.font_family;
            if self.ui_config.font_size != size {
                self.ui_config.font_size = size;
                self.state.settings.sync_font_size(size);
            }
            if style_changed {
                self.applied_layout = None;
                self.sync_terminal_style();
            }
        }
        if manual {
            self.show_toast("Personalization reloaded", false);
        }
    }

    pub(super) fn sync_terminal_style(&mut self) {
        let zoomed = self.state.zoomed();
        if self.applied_layout.replace(zoomed).is_some_and(|previous| {
            previous == zoomed
                || self.ui_config.terminal_style(previous) == self.ui_config.terminal_style(zoomed)
        }) {
            return;
        }
        let style = self.ui_config.terminal_style(zoomed);
        if let Some(renderer) = &mut self.renderer
            && renderer.set_style(style)
        {
            self.schedule_resize_flush();
        }
        self.apply_theme(self.ui_config.theme);
    }

    fn apply_theme(&mut self, theme: ThemeName) {
        self.ui_config.theme = theme;
        self.state.set_theme(theme);
        if let Some(renderer) = &mut self.renderer {
            let mut theme = Theme::from_preset(theme);
            if let Some(palette) = self.ui_config.terminal_style(self.state.zoomed()).palette {
                theme.ansi_16 = palette;
            }
            renderer.set_theme(theme);
        }
        for pane in self.state.panes.values_mut() {
            pane.mark_all_visible_dirty();
        }
        self.request_redraw();
    }
}

impl DaedalusApp {
    pub(super) fn change_controls(
        &mut self,
        preview: daedalus_ui::view_preferences::ControlsChange,
    ) {
        let restoring = preview.restoring;
        match self.preferences.apply_controls(&preview) {
            Ok(config) => {
                self.ui_config
                    .personalization
                    .apply_controls(&config.unwrap_or_default().personalization);
                self.chord = Default::default();
                self.applied_layout = None;
                self.sync_terminal_style();
                self.request_redraw();
                self.show_toast(
                    if restoring {
                        if preview.invalid_bindings {
                            "Profile restored. Fix invalid controls before reloading."
                        } else {
                            "Controls restored"
                        }
                    } else {
                        "Controls reset. Restore backup is available in Preferences."
                    },
                    false,
                );
            }
            Err(error) => self.state.settings.show_error(error),
        }
    }
}
