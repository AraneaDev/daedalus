use crate::agent_board::Tab;
use crate::theme::ThemeName;
use daedalus_proto::WorkspaceId;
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
    profile: PathBuf,
    workspaces: PathBuf,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceViewPreferences {
    pub sidebar: Option<bool>,
    pub board: Option<bool>,
    pub board_tab: Tab,
    pub board_inbox: Option<String>,
    pub search_case: bool,
}

impl ViewPreferences {
    pub fn new(profile: &Path, endpoint: &Path) -> Self {
        let profile = profile.with_added_extension("views");
        Self {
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

    pub fn theme(&self) -> Option<ThemeName> {
        ThemeName::from_name(&read::<String>(&self.profile.join("theme.json"))?)
    }

    pub fn save_theme(&self, theme: ThemeName) -> Result<(), String> {
        write(&self.profile.join("theme.json"), &theme.as_str())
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
            board_tab: Tab::Inbox,
            board_inbox: Some("reviewer".into()),
            search_case: true,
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
        a.save_theme(ThemeName::DaedalusLight).unwrap();
        assert_eq!(b.theme(), Some(ThemeName::DaedalusLight));
    }
}
