use daedalus_proto::{PaneRole, WidgetConfig, WorkspaceId};
use std::{collections::HashMap, fs, io::ErrorKind, path::Path};
use tracing::warn;

/// The daemon's pane widget settings double as the local per-workspace widget file.
/// TOML leaves out unset `Option` fields, so the file never carries the `None` overrides.
pub type WorkspaceWidgets = daedalus_proto::workbench::PaneWidgets;

pub(crate) trait WorkspaceWidgetsExt {
    fn for_role(&self, role: PaneRole) -> Option<&WidgetConfig>;
    fn includes(&self, role: PaneRole, automatic: bool) -> bool;
}

impl WorkspaceWidgetsExt for WorkspaceWidgets {
    fn for_role(&self, role: PaneRole) -> Option<&WidgetConfig> {
        match role {
            PaneRole::Service => Some(&self.service),
            PaneRole::Runner => Some(&self.runner),
            _ => None,
        }
    }

    fn includes(&self, role: PaneRole, automatic: bool) -> bool {
        match role {
            PaneRole::Service => self.service_enabled.unwrap_or(automatic),
            PaneRole::Runner => self.runner_enabled.unwrap_or(automatic),
            PaneRole::Agent => false,
        }
    }
}

/// Each workspace has its own file so saves in different workspaces are independent.
pub fn load_all(directory: &Path) -> HashMap<WorkspaceId, WorkspaceWidgets> {
    let files = match fs::read_dir(directory) {
        Ok(files) => files,
        Err(err) if err.kind() == ErrorKind::NotFound => return HashMap::new(),
        Err(err) => {
            warn!(%err, path = %directory.display(), "could not read workspace widgets");
            return HashMap::new();
        }
    };
    files
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if path.extension()?.to_str()? != "toml" {
                return None;
            }
            let id = WorkspaceId(uuid::Uuid::parse_str(path.file_stem()?.to_str()?).ok()?);
            match load_from(&path) {
                Ok(Some(widgets)) => Some((id, widgets)),
                Ok(None) => None,
                Err(err) => {
                    warn!(%err, path = %path.display(), "could not load workspace widgets");
                    None
                }
            }
        })
        .collect()
}

pub fn load(directory: &Path, id: WorkspaceId) -> Result<Option<WorkspaceWidgets>, String> {
    load_from(&directory.join(format!("{id}.toml")))
}

fn load_from(path: &Path) -> Result<Option<WorkspaceWidgets>, String> {
    match fs::read_to_string(path) {
        Ok(contents) => toml::from_str(&contents)
            .map(Some)
            .map_err(|err| err.to_string()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.to_string()),
    }
}

pub fn save(
    directory: &Path,
    workspace: WorkspaceId,
    widgets: &WorkspaceWidgets,
) -> Result<(), String> {
    update(directory, workspace, |_| Ok(widgets.clone())).map(|_| ())
}

pub fn update(
    directory: &Path,
    workspace: WorkspaceId,
    edit: impl FnOnce(WorkspaceWidgets) -> Result<WorkspaceWidgets, String>,
) -> Result<WorkspaceWidgets, String> {
    let path = directory.join(format!("{workspace}.toml"));
    let _lock = crate::assignments::lock_for_write(&path)?;
    let widgets = edit(load_from(&path)?.unwrap_or_default())?;
    let contents = toml::to_string_pretty(&widgets)
        .map_err(|err| format!("Could not serialize workspace widget settings: {err}"))?;
    crate::assignments::write_atomic(&path, &contents)?;
    Ok(widgets)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The widget files are TOML, which leaves out `None` fields by itself, so these exact
    // texts hold without any `skip_serializing_if` on the shared proto type.
    #[test]
    fn widget_files_keep_their_exact_toml_text() {
        let set = WorkspaceWidgets {
            service: WidgetConfig {
                preset: Some("web".into()),
                show_duration: Some(true),
                ..Default::default()
            },
            runner: WidgetConfig {
                label: Some("Compiler".into()),
                show_warnings: Some(false),
                ..Default::default()
            },
            service_enabled: Some(true),
            runner_enabled: Some(false),
            hide_cargo_test: true,
            hide_cargo_check: false,
        };
        let partial = WorkspaceWidgets {
            service_enabled: None,
            hide_cargo_check: true,
            ..set.clone()
        };
        let cases = [
            (
                WorkspaceWidgets::default(),
                "hide_cargo_test = false\nhide_cargo_check = false\n\n[service]\n\n[runner]\n",
            ),
            (
                set,
                "service_enabled = true\nrunner_enabled = false\nhide_cargo_test = true\n\
                 hide_cargo_check = false\n\n[service]\npreset = \"web\"\nshow_duration = true\n\n\
                 [runner]\nlabel = \"Compiler\"\nshow_warnings = false\n",
            ),
            (
                partial,
                "runner_enabled = false\nhide_cargo_test = true\nhide_cargo_check = true\n\n\
                 [service]\npreset = \"web\"\nshow_duration = true\n\n\
                 [runner]\nlabel = \"Compiler\"\nshow_warnings = false\n",
            ),
        ];
        for (widgets, expected) in cases {
            let text = toml::to_string_pretty(&widgets).unwrap();
            assert_eq!(text, expected);
            assert_eq!(toml::from_str::<WorkspaceWidgets>(&text).unwrap(), widgets);
        }
    }

    #[test]
    fn widget_overrides_round_trip_and_stay_in_their_workspace() {
        let directory = tempfile::tempdir().unwrap();
        let id = WorkspaceId::new();
        let widgets = WorkspaceWidgets {
            runner: WidgetConfig {
                preset: Some("cargo-check".into()),
                label: Some("Compiler".into()),
                show_warnings: Some(false),
                ..Default::default()
            },
            ..Default::default()
        };
        save(directory.path(), id, &widgets).unwrap();
        assert_eq!(load_all(directory.path()), HashMap::from([(id, widgets)]));
        save(directory.path(), id, &WorkspaceWidgets::default()).unwrap();
        assert_eq!(load_all(directory.path())[&id], WorkspaceWidgets::default());
    }
}
