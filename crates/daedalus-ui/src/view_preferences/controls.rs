use super::ViewPreferences;
use crate::{assignments::write_atomic, config::UiConfig};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
use toml_edit::{DocumentMut, Item};

/// The digest binds approval to the exact file, including comments and unrelated settings.
/// Keep the config itself out of debug output and out of the dialog state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlsChange {
    pub keys: Vec<String>,
    pub layouts: Vec<String>,
    pub restoring: bool,
    pub invalid_bindings: bool,
    digest: [u8; 32],
}

struct Plan {
    preview: ControlsChange,
    original: String,
    reset: String,
    restored_config: Option<UiConfig>,
    default_config: UiConfig,
}

fn take_section(doc: &mut DocumentMut, section: &str, labels: &mut Vec<String>) {
    let Some(item) = doc
        .get_mut("personalization")
        .and_then(Item::as_table_like_mut)
        .and_then(|prefs| prefs.remove(section))
    else {
        return;
    };
    let Some(table) = item.as_table_like() else {
        labels.push(section.to_string());
        return;
    };
    for (name, value) in table.iter() {
        labels.push(match value.as_str() {
            Some(target) => format!("{name} = {target}"),
            None => name.to_owned(),
        });
    }
}

impl ViewPreferences {
    fn controls_backup(&self) -> PathBuf {
        self.profile.join("controls-backup.toml")
    }

    pub fn has_controls_backup(&self) -> bool {
        self.controls_backup().is_file()
    }

    pub fn preview_controls(&self, restoring: bool) -> Result<ControlsChange, String> {
        Ok(self.controls_plan(restoring)?.preview)
    }

    fn controls_plan(&self, restoring: bool) -> Result<Plan, String> {
        let current = match fs::read_to_string(&self.config) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !restoring => {
                return Err("Controls already use the defaults".into());
            }
            Err(e) => return Err(format!("Could not read configuration: {e}")),
        };
        let original = if restoring {
            fs::read_to_string(self.controls_backup())
                .map_err(|e| format!("Could not read controls backup: {e}"))?
        } else {
            current.clone()
        };
        let mut doc = original
            .parse::<DocumentMut>()
            .map_err(|e| e.message().to_owned())?;
        let mut keys = Vec::new();
        take_section(&mut doc, "keys", &mut keys);
        take_section(&mut doc, "bindings", &mut keys);
        // A bad chord must not prevent restoring a valid layout.
        let restored = UiConfig::parse(&original).ok();
        let invalid_bindings = restored.is_none();
        let restored_config = restored.or_else(|| UiConfig::parse(&doc.to_string()).ok());
        let mut layouts = Vec::new();
        take_section(&mut doc, "layouts", &mut layouts);
        if keys.is_empty() && layouts.is_empty() {
            return Err("Controls already use the defaults".into());
        }
        let reset = doc.to_string();
        // Only controls are applied live. Use startup semantics for unrelated
        // settings such as a font size that startup accepts and clamps.
        let default_config = UiConfig::parse(&reset).map_err(|e| e.message().to_owned())?;
        if restoring && current != reset {
            return Err("Configuration changed since reset. Restore would overwrite edits.".into());
        }
        let preview = ControlsChange {
            keys,
            layouts,
            restoring,
            invalid_bindings,
            digest: Sha256::digest(&original).into(),
        };
        Ok(Plan {
            preview,
            original,
            reset,
            restored_config,
            default_config,
        })
    }

    /// The private backup is the original TOML, including invalid bindings. Both
    /// control groups change in one rename. A crash before it leaves the original
    /// active, while a crash after it leaves a complete, restorable backup.
    pub fn apply_controls(&self, change: &ControlsChange) -> Result<Option<UiConfig>, String> {
        self.commit_controls(change, write_atomic)
    }

    fn commit_controls(
        &self,
        change: &ControlsChange,
        publish: impl FnOnce(&Path, &str) -> Result<(), String>,
    ) -> Result<Option<UiConfig>, String> {
        fs::create_dir_all(&self.profile).map_err(|e| e.to_string())?;
        let lock = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.profile.join("controls.lock"))
            .map_err(|e| e.to_string())?;
        lock.try_lock()
            .map_err(|_| "Controls are being changed in another window")?;
        let plan = self.controls_plan(change.restoring)?;
        if plan.preview != *change {
            return Err("Configuration changed. Preview the controls again.".into());
        }
        let path = self.config.canonicalize().map_err(|e| e.to_string())?;
        if !change.restoring {
            write_atomic(&self.controls_backup(), &plan.original)
                .map_err(|e| format!("Could not back up controls: {e}"))?;
            #[cfg(unix)]
            fs::File::open(&self.profile)
                .and_then(|dir| dir.sync_all())
                .map_err(|e| e.to_string())?;
        }
        let (expected, replacement, config) = if change.restoring {
            (plan.reset, plan.original, plan.restored_config)
        } else {
            (plan.original, plan.reset, Some(plan.default_config))
        };
        // An external editor does not share the window lock and may have saved
        // changes while the backup was being flushed.
        if fs::read_to_string(&path).map_err(|e| e.to_string())? != expected {
            return Err("Configuration changed. Preview the controls again.".into());
        }
        publish(&path, &replacement)?;
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGINAL: &str = r#"# Keep the user's editor
editor = "vim"
[panels.runner]
command = ["cargo", "test"] # keep this command
[personalization]
scroll_speed = 2.0
[personalization.keys]
zoom = 'Q' # reserved
[personalization.layouts.split]
font_size = 23.0
[personalization.bindings]
"i t" = "terminal:2"
"#;

    #[test]
    fn reset_controls_backup_recovers_invalid_keys_and_restores_exact_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        fs::write(&config, ORIGINAL).unwrap();
        let prefs = ViewPreferences::new(&config, Path::new("local"));
        let reset = prefs.preview_controls(false).unwrap();
        assert_eq!(reset.keys, ["zoom = Q", "i t = terminal:2"]);
        assert_eq!(reset.layouts, ["split"]);
        assert!(reset.invalid_bindings);
        // Cancelling the preview does not even create a preferences directory.
        assert!(!prefs.profile.exists());
        assert_eq!(fs::read_to_string(&config).unwrap(), ORIGINAL);

        let defaults = prefs.apply_controls(&reset).unwrap().unwrap();
        assert_eq!(
            defaults.terminal_style(false).size,
            crate::config::DEFAULT_FONT_SIZE
        );
        assert_eq!(defaults.personalization.scroll_speed, 2.);
        let text = fs::read_to_string(&config).unwrap();
        assert!(text.starts_with(ORIGINAL.split("[personalization.keys]").next().unwrap()));
        assert!(!text.contains("personalization.keys"));
        assert!(!text.contains("personalization.layouts"));
        assert!(!text.contains("personalization.bindings"));
        assert!(prefs.preview_controls(false).is_err());
        assert!(prefs.apply_controls(&reset).is_err());

        let reopened = ViewPreferences::new(&config, Path::new("another endpoint"));
        assert!(reopened.has_controls_backup());
        let restore = reopened.preview_controls(true).unwrap();
        let restored = reopened.apply_controls(&restore).unwrap().unwrap();
        assert_eq!(restored.terminal_style(false).size, 23.);
        assert_eq!(fs::read_to_string(&config).unwrap(), ORIGINAL);
    }

    #[test]
    fn reset_controls_backup_accepts_font_size_clamped_at_startup() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        let original = "font_size = 40.0\n[personalization.keys]\nzoom = 'Q'\n";
        fs::write(&config, original).unwrap();
        let prefs = ViewPreferences::new(&config, Path::new("local"));
        let reset = prefs.preview_controls(false).unwrap();
        assert!(reset.invalid_bindings);
        let defaults = prefs.apply_controls(&reset).unwrap().unwrap();
        assert_eq!(defaults.font_size, crate::config::MAX_FONT_SIZE);
        assert_eq!(fs::read_to_string(&config).unwrap(), "font_size = 40.0\n");
        let restore = prefs.preview_controls(true).unwrap();
        prefs.apply_controls(&restore).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), original);
    }

    #[test]
    fn reset_controls_backup_failure_and_interruption_leave_both_groups_intact() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        fs::write(&config, ORIGINAL).unwrap();
        let prefs = ViewPreferences::new(&config, Path::new("local"));
        let change = prefs.preview_controls(false).unwrap();
        fs::create_dir_all(prefs.controls_backup()).unwrap();
        assert!(
            prefs
                .apply_controls(&change)
                .unwrap_err()
                .contains("back up")
        );
        assert_eq!(fs::read_to_string(&config).unwrap(), ORIGINAL);
        fs::remove_dir(prefs.controls_backup()).unwrap();

        let interrupted = prefs.commit_controls(&change, |_, _| Err("interrupted".into()));
        assert_eq!(interrupted.unwrap_err(), "interrupted");
        assert_eq!(
            fs::read_to_string(prefs.controls_backup()).unwrap(),
            ORIGINAL
        );
        assert_eq!(fs::read_to_string(&config).unwrap(), ORIGINAL);
        prefs.apply_controls(&change).unwrap();
        let reset = fs::read_to_string(&config).unwrap();
        let restore = prefs.preview_controls(true).unwrap();
        assert!(
            prefs
                .commit_controls(&restore, |_, _| Err("interrupted".into()))
                .is_err()
        );
        assert_eq!(fs::read_to_string(&config).unwrap(), reset);
        prefs.apply_controls(&restore).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), ORIGINAL);
    }

    #[test]
    fn reset_controls_backup_refuses_stale_preview_and_later_edits() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        let prefs = ViewPreferences::new(&config, Path::new("local"));
        let valid = "personalization = { keys = { settings = 'i' }, layouts = { zoomed = { font_size = 21.0 } } }\n";
        fs::write(&config, valid).unwrap();
        let stale = prefs.preview_controls(false).unwrap();
        assert!(!stale.invalid_bindings);
        let edited = format!("{valid}editor = 'nano'\n");
        fs::write(&config, &edited).unwrap();
        assert!(prefs.apply_controls(&stale).is_err());
        assert!(!prefs.has_controls_backup());
        assert_eq!(fs::read_to_string(&config).unwrap(), edited);

        prefs
            .apply_controls(&prefs.preview_controls(false).unwrap())
            .unwrap();
        let restore = prefs.preview_controls(true).unwrap();
        let recovered = prefs.apply_controls(&restore).unwrap().unwrap();
        assert_eq!(recovered, UiConfig::parse(&edited).unwrap());
        assert_eq!(fs::read_to_string(&config).unwrap(), edited);
        prefs
            .apply_controls(&prefs.preview_controls(false).unwrap())
            .unwrap();
        fs::write(&config, "editor = 'emacs'").unwrap();
        assert!(prefs.apply_controls(&restore).is_err());
        assert_eq!(fs::read_to_string(&config).unwrap(), "editor = 'emacs'");
    }
}
