use super::DaedalusApp;
use daedalus_ui::theme::{Theme, ThemeName};
use daedalus_ui::view_preferences::WorkspaceViewPreferences;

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

    pub(super) fn next_theme(&mut self) {
        let presets = ThemeName::ALL;
        let index = presets
            .iter()
            .position(|theme| *theme == self.ui_config.theme)
            .unwrap_or(0);
        self.apply_theme(presets[(index + 1) % presets.len()]);
    }

    pub(super) fn toggle_standard_theme(&mut self) {
        self.apply_theme(self.ui_config.theme.standard_toggle_target());
    }

    fn apply_theme(&mut self, theme: ThemeName) {
        self.ui_config.theme = theme;
        self.state.settings.diagnostics.theme = theme;
        if let Some(renderer) = &mut self.renderer {
            renderer.set_theme(Theme::from_preset(theme));
        }
        for pane in self.state.panes.values_mut() {
            pane.mark_all_visible_dirty();
        }
        if let Err(error) = self.preferences.save_theme(theme) {
            self.state.settings.error = Some(format!(
                "Theme changed for this session. Could not save it: {error}"
            ));
        }
        self.request_redraw();
    }
}
