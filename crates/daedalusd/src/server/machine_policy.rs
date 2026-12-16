#[cfg(unix)]
use crate::file_read::{open_relative, open_workspace_path};
#[cfg(unix)]
use nix::unistd::Uid;
use serde::de::DeserializeOwned;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{io::Read, path::Path};

/// Reopen the policy for each authorization. Keep the validated directory
/// descriptor for the final lookup so a path change cannot redirect it.
pub(super) fn load<T: DeserializeOwned>(state: &Path, suffix: &str, max: u64) -> Option<T> {
    #[cfg(windows)]
    let file = super::machine_windows::policy(state, suffix)?;
    #[cfg(unix)]
    let file = open_private(state, suffix, max)?;
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > max {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

#[cfg(unix)]
fn open_private(state: &Path, suffix: &str, max: u64) -> Option<std::fs::File> {
    let dir = open_workspace_path(state.parent()?, Path::new(""), true).ok()?;
    let owner = Uid::effective().as_raw();
    let folder = dir.metadata().ok()?;
    if folder.uid() != owner || folder.mode() & 0o022 != 0 {
        return None;
    }
    let mut name = state.file_name()?.to_owned();
    name.push(suffix);
    let file = open_relative(dir, Path::new(&name), false).ok()?;
    let meta = file.metadata().ok()?;
    if meta.uid() != owner || meta.mode() & 0o077 != 0 || meta.nlink() != 1 || meta.len() > max {
        return None;
    }
    Some(file)
}
