mod controls;
pub use controls::ControlsChange;

use crate::{agent_preset::AgentPreset, config::clamp_font_size, theme::ThemePreference};
use daedalus_proto::{PaneId, WorkspaceId};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub fn endpoint_scope(endpoint: &Path) -> String {
    let hash = endpoint
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .fold(0xcbf29ce484222325u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
        });
    format!("{hash:016x}")
}

pub struct ViewPreferences {
    config: PathBuf,
    profile: PathBuf,
    workspaces: PathBuf,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceViewPreferences {
    pub titles: DisplayTitles,
    pub sidebar: Option<bool>,
    pub board: Option<bool>,
    pub search_case: bool,
    /// Questions to the person dismissed on this device, by event sequence, newest last.
    pub dismissed_asks: Vec<u64>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplayTitles {
    /// None keeps the original name. Saving an empty title follows live activity.
    pub workspace: Option<String>,
    /// Remember the shared name at opt-in so a later rename takes precedence.
    pub automatic_tasks: std::collections::HashMap<uuid::Uuid, String>,
}

/// How many dismissed questions a workspace remembers.
pub const DISMISSED_ASKS_KEPT: usize = 200;

impl ViewPreferences {
    pub fn new(profile: &Path, endpoint: &Path) -> Self {
        let config = profile.to_owned();
        let profile = profile.with_added_extension("views");
        Self {
            config,
            workspaces: profile.join(endpoint_scope(endpoint)),
            profile,
        }
    }

    pub fn workspace(&self, id: WorkspaceId) -> WorkspaceViewPreferences {
        read(&self.workspaces.join(format!("{id}.json"))).unwrap_or_default()
    }

    pub fn save_workspace(
        &self,
        id: WorkspaceId,
        view: &WorkspaceViewPreferences,
    ) -> Result<(), String> {
        write(&self.workspaces.join(format!("{id}.json")), view)
    }

    pub fn right_click_program(&self, pane: PaneId) -> bool {
        read(&self.workspaces.join(format!("right-click-{pane}.json"))).unwrap_or_default()
    }

    pub fn save_right_click_program(&self, pane: PaneId, program: bool) -> Result<(), String> {
        write(
            &self.workspaces.join(format!("right-click-{pane}.json")),
            &program,
        )
    }

    pub fn theme(&self) -> Option<ThemePreference> {
        ThemePreference::from_name(&read::<String>(&self.profile.join("theme.json"))?)
    }

    pub fn save_theme(&self, theme: ThemePreference) -> Result<(), String> {
        write(&self.profile.join("theme.json"), &theme.as_str())
    }

    pub fn worktree_parent(&self) -> Option<PathBuf> {
        read::<Option<PathBuf>>(&self.workspaces.join("worktree-parent.json")).flatten()
    }

    pub fn save_worktree_parent(&self, parent: Option<&Path>) -> Result<(), String> {
        write(&self.workspaces.join("worktree-parent.json"), &parent)
    }

    pub fn default_agent(&self) -> Option<AgentPreset> {
        AgentPreset::from_cli_name(&read::<String>(&self.profile.join("default-agent.json"))?)
    }

    pub fn save_default_agent(&self, preset: AgentPreset) -> Result<(), String> {
        write(
            &self.profile.join("default-agent.json"),
            &preset.short_name(),
        )
    }

    /// The shape the Start dialog last started a team with, on this device.
    pub fn last_team_shape(&self) -> Option<String> {
        read::<String>(&self.profile.join("team-shape.json"))
    }

    pub fn save_last_team_shape(&self, shape: &str) -> Result<(), String> {
        write(&self.profile.join("team-shape.json"), &shape)
    }

    pub fn alerts(&self) -> crate::config::AlertPreferences {
        read(&self.profile.join("alerts.json")).unwrap_or_default()
    }

    pub fn save_alerts(&self, alerts: &crate::config::AlertPreferences) -> Result<(), String> {
        write(&self.profile.join("alerts.json"), alerts)
    }

    pub fn terminal_font_size(&self) -> Option<f32> {
        read::<f32>(&self.profile.join("terminal-font.json"))
            .filter(|value| value.is_finite())
            .map(clamp_font_size)
    }

    pub fn save_terminal_font_size(&self, size: f32) -> Result<(), String> {
        write(&self.profile.join("terminal-font.json"), &size)
    }

    pub fn sidebar_panel_default(&self, panel: crate::sidebar_content::SidebarPanel) -> bool {
        read(&self.sidebar_panel_path(panel)).unwrap_or_default()
    }

    pub fn save_sidebar_panel_default(
        &self,
        panel: crate::sidebar_content::SidebarPanel,
        open: bool,
    ) -> Result<(), String> {
        write(&self.sidebar_panel_path(panel), &open)
    }

    fn sidebar_panel_path(&self, panel: crate::sidebar_content::SidebarPanel) -> PathBuf {
        use crate::sidebar_content::SidebarPanel;
        self.profile.join(match panel {
            SidebarPanel::Details => "open-workspace-details.json",
            SidebarPanel::RecentActions => "open-recent-actions.json",
        })
    }
}

pub(crate) fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    match fs::read(path) {
        Ok(data) => match serde_json::from_slice(&data) {
            Ok(value) => Some(value),
            Err(error) => {
                tracing::warn!(%error, "Invalid local workbench preferences");
                None
            }
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => {
            tracing::warn!(%error, "Could not read local workbench preferences");
            None
        }
    }
}

pub(crate) fn write<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let text = serde_json::to_string(value).map_err(|error| error.to_string())?;
    crate::assignments::write_atomic(path, &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_views_are_scoped_to_endpoint_and_theme_is_profile_local() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile.toml");
        let a = ViewPreferences::new(&profile, Path::new("ssh://a"));
        let b = ViewPreferences::new(&profile, Path::new("ssh://b"));
        let id = WorkspaceId::new();
        let view = WorkspaceViewPreferences {
            sidebar: Some(false),
            board: Some(true),
            search_case: true,
            dismissed_asks: vec![7],
            ..Default::default()
        };
        a.save_workspace(id, &view).unwrap();
        assert_eq!(
            ViewPreferences::new(&profile, Path::new("ssh://a")).workspace(id),
            view
        );
        assert_eq!(
            a.workspace(WorkspaceId::new()),
            WorkspaceViewPreferences::default()
        );
        assert_eq!(b.workspace(id), WorkspaceViewPreferences::default());
        let theme = ThemePreference::Preset(crate::theme::ThemeName::DaedalusLight);
        a.save_theme(theme).unwrap();
        a.save_default_agent(AgentPreset::Claude).unwrap();
        a.save_terminal_font_size(15.5).unwrap();
        a.save_last_team_shape("Build + review").unwrap();
        assert_eq!(b.last_team_shape().as_deref(), Some("Build + review"));
        assert_eq!(b.theme(), Some(theme));
        assert_eq!(b.default_agent(), Some(AgentPreset::Claude));
        assert_eq!(b.terminal_font_size(), Some(15.5));
        let other_profile =
            ViewPreferences::new(&dir.path().join("other.toml"), Path::new("ssh://a"));
        assert_eq!(other_profile.theme(), None);
        assert_eq!(other_profile.default_agent(), None);
        assert_eq!(other_profile.terminal_font_size(), None);
        assert_eq!(other_profile.last_team_shape(), None);
    }
}

#[cfg(test)]
#[test]
fn worktree_parent_is_scoped_to_endpoint_and_can_be_reset() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile.toml");
    let prefs = || ViewPreferences::new(&profile, Path::new("local"));
    let parent = dir.path().join("Work trees");
    assert_eq!(prefs().worktree_parent(), None);
    prefs().save_worktree_parent(Some(&parent)).unwrap();
    assert_eq!(prefs().worktree_parent(), Some(parent));
    assert_eq!(
        ViewPreferences::new(&profile, Path::new("other")).worktree_parent(),
        None
    );
    prefs().save_worktree_parent(None).unwrap();
    assert_eq!(prefs().worktree_parent(), None);
}
