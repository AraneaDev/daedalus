use std::io::ErrorKind;
use std::path::Path;

use daedalus_proto::default_config_file_path;
use serde::Deserialize;
use tracing::warn;

use crate::agent_preset::AgentPreset;
use crate::theme::ThemeName;

pub const DEFAULT_FONT_SIZE: f32 = 14.0;
pub const MIN_FONT_SIZE: f32 = 8.0;
pub const MAX_FONT_SIZE: f32 = 32.0;

/// Clamps `size` to `[MIN_FONT_SIZE, MAX_FONT_SIZE]`, falling back to `DEFAULT_FONT_SIZE` if non-finite.
pub fn clamp_font_size(size: f32) -> f32 {
    if size.is_finite() {
        size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
    } else {
        DEFAULT_FONT_SIZE
    }
}

/// User-level UI configuration loaded from `~/.config/daedalus/config.toml`.
#[derive(Debug, Clone, PartialEq)]
pub struct UiConfig {
    pub labels: crate::labels::Labels,
    pub personalization: crate::personalization::Personalization,
    pub font_family: Option<String>,
    pub font_size: f32,
    pub default_agent: AgentPreset,
    pub theme: ThemeName,
    pub alerts: AlertPreferences,
    pub notification_ping: bool,
    pub notify_blocked: bool,
    pub desktop_notifications: bool,
    pub notify_done: bool,
    pub reduced_motion: bool,
    pub editor: Option<String>,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            labels: Default::default(),
            personalization: Default::default(),
            font_family: None,
            font_size: DEFAULT_FONT_SIZE,
            default_agent: AgentPreset::Shell,
            theme: ThemeName::DaedalusDark,
            alerts: Default::default(),
            notification_ping: false,
            notify_blocked: true,
            desktop_notifications: false,
            notify_done: true,
            reduced_motion: false,
            editor: None,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct RawUiConfig {
    #[serde(default)]
    labels: crate::labels::Labels,
    #[serde(default)]
    personalization: crate::personalization::Personalization,
    #[serde(default)]
    font_family: Option<String>,
    #[serde(default)]
    font_size: Option<f32>,
    #[serde(default)]
    default_agent: Option<String>,
    #[serde(default)]
    theme: Option<String>,
    #[serde(default)]
    notification_ping: bool,
    notify_blocked: Option<bool>,
    #[serde(default)]
    desktop_notifications: bool,
    notify_done: Option<bool>,
    #[serde(default)]
    reduced_motion: bool,
    #[serde(default)]
    editor: Option<String>,
}

fn normalize_non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Device-local choices, separate from workspace data and the shared config.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, Deserialize)]
#[serde(default)]
pub struct AlertPreferences {
    pub desktop: Option<bool>,
    pub terminal: bool,
    pub top: bool,
    pub delay_seconds: u8,
    pub sound: Option<std::path::PathBuf>,
}

impl UiConfig {
    pub fn desktop_enabled(&self) -> bool {
        self.alerts.desktop.unwrap_or(self.desktop_notifications)
    }

    pub fn external_alerts(&self) -> bool {
        self.desktop_enabled() || self.alerts.terminal || self.alerts.sound.is_some()
    }

    /// Parses `config.toml` contents into a [`UiConfig`], clamping out-of-range values
    /// and falling back cleanly for unknown enum strings.
    pub fn parse(contents: &str) -> Result<Self, toml::de::Error> {
        let raw: RawUiConfig = toml::from_str(contents)?;
        Ok(Self::from_raw(raw))
    }

    /// Reject invalid edits instead of silently clamping a live terminal.
    pub fn parse_for_reload(contents: &str) -> Result<Self, String> {
        let raw: RawUiConfig =
            toml::from_str(contents).map_err(|e: toml::de::Error| e.message().to_owned())?;
        if raw
            .font_size
            .is_some_and(|size| !(MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(&size))
        {
            return Err("font_size must be between 8 and 32".into());
        }
        Ok(Self::from_raw(raw))
    }

    fn from_raw(raw: RawUiConfig) -> Self {
        let defaults = Self::default();

        let font_size = raw
            .font_size
            .map(clamp_font_size)
            .unwrap_or(defaults.font_size);

        let default_agent = match normalize_non_empty(raw.default_agent) {
            Some(name) => match AgentPreset::from_cli_name(&name) {
                Some(preset) => preset,
                None => {
                    warn!(
                        default_agent = %name,
                        "unknown default_agent in config.toml; falling back to default"
                    );
                    defaults.default_agent
                }
            },
            None => defaults.default_agent,
        };

        let theme = match normalize_non_empty(raw.theme) {
            Some(name) => match ThemeName::from_name(&name) {
                Some(preset) => preset,
                None => {
                    warn!(
                        theme = %name,
                        "unknown theme in config.toml; falling back to daedalus-dark"
                    );
                    defaults.theme
                }
            },
            None => defaults.theme,
        };

        Self {
            labels: raw.labels,
            personalization: raw.personalization,
            font_family: normalize_non_empty(raw.font_family),
            font_size,
            default_agent,
            theme,
            alerts: Default::default(),
            notification_ping: raw.notification_ping,
            notify_blocked: raw.notify_blocked.unwrap_or(defaults.notify_blocked),
            desktop_notifications: raw.desktop_notifications,
            notify_done: raw.notify_done.unwrap_or(defaults.notify_done),
            reduced_motion: raw.reduced_motion,
            editor: normalize_non_empty(raw.editor),
        }
    }

    /// Loads UI configuration from `path`, or `daedalus_proto::default_config_file_path()`
    /// when `path` is `None`.
    ///
    /// Missing files return [`UiConfig::default()`] silently. Unreadable or malformed TOML
    /// files log a warning via `tracing::warn!` and return [`UiConfig::default()`].
    pub fn load(path: Option<&Path>) -> Self {
        let owned_default;
        let resolved = match path {
            Some(p) => p,
            None => {
                owned_default = default_config_file_path();
                &owned_default
            }
        };

        let contents = match std::fs::read_to_string(resolved) {
            Ok(c) => c,
            Err(err) if err.kind() == ErrorKind::NotFound => return Self::default(),
            Err(err) => {
                warn!(
                    path = %resolved.display(),
                    error = %err,
                    "failed to read config.toml; using defaults"
                );
                return Self::default();
            }
        };

        match Self::parse(&contents) {
            Ok(cfg) => cfg,
            Err(err) => {
                warn!(
                    path = %resolved.display(),
                    error = %err,
                    "malformed config.toml; using defaults"
                );
                Self::default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn loads_valid_toml_config() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");
        std::fs::write(
            &cfg_path,
            r#"
notification_ping = true
reduced_motion = true
font_family = "JetBrains Mono"
font_size = 16.5
default_agent = "claude"
theme = "catppuccin-mocha"
editor = "code --goto {path}:{line}:{col}"
"#,
        )
        .unwrap();

        let cfg = UiConfig::load(Some(&cfg_path));
        assert!(cfg.notification_ping && cfg.reduced_motion);
        assert_eq!(cfg.font_family.as_deref(), Some("JetBrains Mono"));
        assert_eq!(cfg.font_size, 16.5);
        assert_eq!(cfg.default_agent, AgentPreset::Claude);
        assert_eq!(cfg.theme, ThemeName::CatppuccinMocha);
        assert_eq!(
            cfg.editor.as_deref(),
            Some("code --goto {path}:{line}:{col}")
        );
    }

    #[test]
    fn missing_file_returns_defaults() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("does-not-exist.toml");
        assert_eq!(UiConfig::load(Some(&cfg_path)), UiConfig::default());
    }

    #[test]
    fn malformed_toml_returns_defaults() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");
        std::fs::write(&cfg_path, "font_size = \"not-a-number\"\n[broken").unwrap();
        assert_eq!(UiConfig::load(Some(&cfg_path)), UiConfig::default());
    }

    #[test]
    fn clamps_font_size_and_normalizes_empty_strings() {
        let small = UiConfig::parse(
            r#"
font_family = "   "
font_size = 3.0
editor = ""
"#,
        )
        .unwrap();
        assert_eq!(small.font_family, None);
        assert_eq!(small.font_size, MIN_FONT_SIZE);
        assert_eq!(small.editor, None);

        let large = UiConfig::parse("font_size = 96.0").unwrap();
        assert_eq!(large.font_size, MAX_FONT_SIZE);

        let nan_cfg = UiConfig::parse("font_size = nan").unwrap();
        assert_eq!(nan_cfg.font_size, DEFAULT_FONT_SIZE);
    }

    #[test]
    fn unknown_theme_and_agent_fall_back_gracefully() {
        let cfg = UiConfig::parse(
            r#"
font_size = 15.0
theme = "nonexistent-theme"
default_agent = "unknown-agent"
"#,
        )
        .unwrap();

        assert_eq!(cfg.font_size, 15.0);
        assert_eq!(cfg.theme, ThemeName::DaedalusDark);
        assert_eq!(cfg.default_agent, AgentPreset::Shell);
    }
}
