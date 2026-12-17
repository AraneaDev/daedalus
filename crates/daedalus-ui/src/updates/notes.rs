use super::{DaedalusApp, Version, data_dir, executable};
use base64::prelude::{BASE64_URL_SAFE_NO_PAD, Engine as _};
use daedalus_ui::state::{ActiveOverlay, ReleaseNotes};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const CURRENT: &str = env!("CARGO_PKG_VERSION");

// Release automation updates the workspace version and this changelog together.
fn replay(version: &str) -> io::Result<ReleaseNotes> {
    let heading = format!("## [{version}]");
    let lines = include_str!("../../../../CHANGELOG.md").lines();
    let notes = lines
        .skip_while(|line| !line.starts_with(&heading))
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
        .filter_map(|line| line.strip_prefix("* "))
        .map(|line| {
            let summary = line.split(" ([").next().unwrap_or(line);
            format!("• {}", summary.replace("**", ""))
        })
        .collect::<Vec<_>>()
        .join("\n");
    if notes.is_empty() {
        return Err(io::Error::other(format!("No release notes for {version}")));
    }
    Ok(ReleaseNotes {
        session: uuid::Uuid::new_v4(),
        title: format!("What changed in Daedalus {version}"),
        text: notes,
        scroll: 0,
        scroll_limit: 0,
    })
}

struct ReleaseNotesLock(fs::File);

impl Drop for ReleaseNotesLock {
    fn drop(&mut self) {
        // A child between fork and exec can still hold the same file description.
        let _ = self.0.unlock();
    }
}

// Hold the lock until a frame containing the text reaches the screen.
// A dropped or failed presentation leaves the old version eligible.
pub(super) struct Pending {
    _lock: ReleaseNotesLock,
    folder: PathBuf,
    current: Version,
}

impl Pending {
    fn presented(self) -> io::Result<()> {
        let mut temp = tempfile::NamedTempFile::new_in(&self.folder)?;
        write!(temp, "{}", self.current)?;
        temp.persist(self.folder.join("version"))?;
        Ok(())
    }
}

fn on_launch(dir: &Path, exe: &Path, version: &str) -> io::Result<Option<Pending>> {
    // The executable path survives replacement and distinguishes side-by-side installs.
    let key = Sha256::digest(exe.as_os_str().as_encoded_bytes());
    let folder = dir
        .join("release-notes")
        .join(BASE64_URL_SAFE_NO_PAD.encode(key.as_slice()));
    fs::create_dir_all(&folder)?;
    let lock = fs::File::options()
        .create(true)
        .read(true)
        .append(true)
        .open(folder.join("lock"))?;
    let lock = match lock.try_lock() {
        Ok(()) => ReleaseNotesLock(lock),
        Err(fs::TryLockError::WouldBlock) => return Ok(None),
        Err(fs::TryLockError::Error(e)) => return Err(e),
    };
    let marker = folder.join("version");
    let parse = |s: &str| Version::parse(s.trim()).map_err(io::Error::other);
    let current = parse(version)?;
    match fs::read_to_string(&marker) {
        Ok(last) => {
            // Keep the high-water mark across rollbacks and ignore build metadata.
            if !current.cmp_precedence(&parse(&last)?).is_gt() {
                return Ok(None);
            }
            return Ok(Some(Pending {
                _lock: lock,
                folder,
                current,
            }));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {} // Fresh install.
        Err(e) => return Err(e),
    }
    Pending {
        _lock: lock,
        folder,
        current,
    }
    .presented()?;
    Ok(None)
}

impl DaedalusApp {
    pub(crate) fn show_upgrade_notes(&mut self) {
        if let Some(notes) = &mut self.state.release_notes {
            if let Some(limit) = self.renderer.as_ref().and_then(|r| r.release_notes_limit()) {
                notes.scroll_limit = limit;
                notes.scroll = notes.scroll.min(limit);
                if let Some(pending) = self.updates.pending_notes.take()
                    && let Err(error) = pending.presented()
                {
                    tracing::warn!(%error, "Could not save displayed release version");
                }
            }
            return;
        }
        if cfg!(test)
            || self.window.is_none()
            || self.updates.notes_checked
            || self.state.active_overlay().is_some()
        {
            return;
        }
        self.updates.notes_checked = true;
        let result = data_dir().and_then(|dir| {
            if let Some(pending) = on_launch(&dir, &executable()?, CURRENT)? {
                self.replay_release_notes()?;
                self.updates.pending_notes = Some(pending);
            }
            Ok(())
        });
        if let Err(error) = result {
            tracing::warn!(%error, "Could not process release notes");
        }
    }

    pub(super) fn replay_release_notes(&mut self) -> io::Result<()> {
        self.state.release_notes = Some(replay(CURRENT)?);
        self.request_redraw();
        Ok(())
    }

    pub(crate) fn navigate_release_notes(&mut self, lines: Option<isize>) {
        if self.state.active_overlay() != Some(ActiveOverlay::ReleaseNotes) {
            return;
        }
        if let Some(lines) = lines {
            if let Some(notes) = &mut self.state.release_notes {
                notes.scroll = notes
                    .scroll
                    .saturating_add_signed(lines)
                    .min(notes.scroll_limit);
            }
        } else {
            self.state.release_notes = None;
            self.updates.pending_notes = None;
        }
        self.request_redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_notes_once() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let exe = dir.join("client");
        assert!(on_launch(dir, &exe, "1.0.0")?.is_none());
        assert!(on_launch(dir, &exe, "1.0.0")?.is_none());
        let interrupted = on_launch(dir, &exe, "1.1.0")?.expect("upgrade");
        assert!(on_launch(dir, &exe, "1.1.0")?.is_none());
        #[cfg(unix)]
        let _inherited = interrupted._lock.0.try_clone()?;
        drop(interrupted);
        let pending = on_launch(dir, &exe, "1.1.0")?.expect("retry failed presentation");
        pending.presented()?;
        assert!(on_launch(dir, &exe, "1.1.0")?.is_none());
        assert!(on_launch(dir, &exe, "1.0.0")?.is_none());
        assert!(on_launch(dir, &exe, "1.1.0+build")?.is_none());
        assert!(on_launch(dir, &dir.join("other"), "2.0.0")?.is_none());
        let notes = replay(CURRENT)?;
        assert!(notes.title.contains(CURRENT));
        assert!(notes.text.starts_with("• "));
        assert!(!notes.text.contains("github.com/"));
        assert!(replay("999.999.999").is_err());
        assert!(on_launch(dir, &exe, "1.1.0")?.is_none());
        Ok(())
    }
}
