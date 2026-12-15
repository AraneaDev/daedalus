//! portable-pty substitutes the home directory if its requested cwd is missing.
//! Keep selected directories stable through spawn and check the original path
//! again before publishing the pane. Never put the temporary fd path in state.
use crate::supervisor::IsolationMode;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub(super) struct LaunchDirectory {
    pub path: PathBuf,
    #[cfg(unix)]
    original: fs::Metadata,
    #[cfg(any(target_os = "linux", windows))]
    _directory: fs::File,
}

impl LaunchDirectory {
    pub fn open(cwd: &Path, mode: IsolationMode) -> io::Result<Self> {
        #[cfg(not(target_os = "linux"))]
        let _ = mode;
        #[cfg(target_os = "linux")]
        let directory = {
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .read(true)
                .custom_flags(nix::libc::O_PATH | nix::libc::O_DIRECTORY)
                .open(cwd)?
        };
        #[cfg(windows)]
        let directory = {
            use std::os::windows::fs::OpenOptionsExt;
            // Open a directory handle without FILE_SHARE_DELETE so the selected
            // directory cannot be renamed or removed during CreateProcess.
            const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
            fs::OpenOptions::new()
                .access_mode(0)
                .share_mode(3)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(cwd)?
        };
        #[cfg(any(target_os = "linux", windows))]
        let original = directory.metadata()?;
        #[cfg(all(unix, not(target_os = "linux")))]
        let original = fs::metadata(cwd)?;
        if !original.is_dir() {
            return Err(io::Error::other("The selected directory is unavailable."));
        }
        #[cfg(target_os = "linux")]
        let path = if mode == IsolationMode::SystemdScope {
            // systemd-run takes --working-directory and does its own chdir
            // after spawn. It cannot depend on a borrowed descriptor.
            cwd.to_owned()
        } else {
            use std::os::fd::AsRawFd;
            // Resolve through the daemon: portable-pty closes inherited fds
            // before exec, including those needed for relative program names.
            let path = PathBuf::from(format!(
                "/proc/{}/fd/{}",
                std::process::id(),
                directory.as_raw_fd()
            ));
            fs::metadata(&path)?;
            path
        };
        #[cfg(not(target_os = "linux"))]
        let path = cwd.to_owned();
        Ok(Self {
            path,
            #[cfg(unix)]
            original,
            #[cfg(any(target_os = "linux", windows))]
            _directory: directory,
        })
    }

    pub fn still_current(&self, cwd: &Path) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            fs::metadata(cwd).is_ok_and(|current| {
                current.dev() == self.original.dev() && current.ino() == self.original.ino()
            })
        }
        #[cfg(windows)]
        cwd.is_dir()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    #[test]
    fn removed_or_replaced_directory_cannot_redirect_a_launch_to_home() {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().join("selected");
        fs::create_dir(&cwd).unwrap();
        let selected = LaunchDirectory::open(&cwd, IsolationMode::PgidFallback).unwrap();
        fs::remove_dir(&cwd).unwrap();
        assert!(
            selected.path.is_dir(),
            "portable-pty must still see the pinned directory"
        );
        assert!(!selected.still_current(&cwd));
        assert!(LaunchDirectory::open(&cwd, IsolationMode::PgidFallback).is_err());
        fs::create_dir(&cwd).unwrap();
        assert!(!selected.still_current(&cwd));
    }
}
