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
        self.set_font_size(size);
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
        let path = &self.machines.profile;
        let result = std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|contents| {
                self.ui_config
                    .personalization
                    .reload(&contents)
                    .map_err(|e| e.message().to_owned())
            });
        if let Err(error) = result {
            self.show_toast(format!("Could not reload personalization: {error}"), true);
            return;
        }
        let prefs = &self.ui_config.personalization;
        if let Some(renderer) = &mut self.renderer
            && renderer.set_spacing(prefs.cell_width, prefs.line_height)
        {
            self.schedule_resize_flush();
        }
        self.apply_theme(self.ui_config.theme);
        self.show_toast("Personalization reloaded", false);
    }

    fn apply_theme(&mut self, theme: ThemeName) {
        self.ui_config.theme = theme;
        self.state.set_theme(theme);
        if let Some(renderer) = &mut self.renderer {
            let mut theme = Theme::from_preset(theme);
            self.ui_config.personalization.apply_palette(&mut theme);
            renderer.set_theme(theme);
        }
        for pane in self.state.panes.values_mut() {
            pane.mark_all_visible_dirty();
        }
        self.request_redraw();
    }
}
