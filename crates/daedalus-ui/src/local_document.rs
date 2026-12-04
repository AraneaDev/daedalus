//! Local TOML transport for the sharing controls and approved client requests.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

pub const SHARING_TEXT_LIMIT: usize = 2 * 1024 * 1024;

pub fn read_text(path: &Path, max_bytes: Option<usize>) -> io::Result<String> {
    let mut file = file_options().read(true).open(path)?;
    require_regular_file(&file)?;
    let mut bytes = Vec::new();
    if let Some(limit) = max_bytes {
        file.take((limit as u64).saturating_add(1))
            .read_to_end(&mut bytes)?;
        if bytes.len() > limit {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "The selected file exceeds the text limit.",
            ));
        }
    } else {
        file.read_to_end(&mut bytes)?;
    }
    String::from_utf8(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

pub fn write_text(path: &Path, text: &str) -> io::Result<()> {
    let existing = match fs::canonicalize(path) {
        Ok(target) => {
            let file = file_options().write(true).open(&target)?;
            require_regular_file(&file)?;
            Some((target, file.metadata()?.permissions()))
        }
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                && fs::symlink_metadata(path)
                    .is_err_and(|error| error.kind() == io::ErrorKind::NotFound) =>
        {
            None
        }
        Err(error) => return Err(error),
    };
    let destination = existing
        .as_ref()
        .map_or(path, |(target, _)| target.as_path());
    let directory = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut staged = tempfile::NamedTempFile::new_in(directory)?;
    staged.write_all(text.as_bytes())?;
    if let Some((_, permissions)) = &existing {
        staged.as_file().set_permissions(permissions.clone())?;
    }
    staged.as_file().sync_all()?;
    if existing.is_some() {
        staged.persist(destination)?;
    } else {
        staged.persist_noclobber(destination)?;
    }
    Ok(())
}

fn file_options() -> OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = File::options();
        // A pipe selected or substituted in the picker must not block the GUI.
        options.custom_flags(nix::libc::O_NONBLOCK);
        options
    }
    #[cfg(not(unix))]
    File::options()
}

fn require_regular_file(file: &File) -> io::Result<()> {
    if file.metadata()?.is_file() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a regular file.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_documents_handle_utf8_limits_and_overwrite_shorter_text() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("document.toml");
        write_text(&path, "name = 'café'").unwrap();
        let shorter = "name = 'ø'";
        write_text(&path, shorter).unwrap();
        assert_eq!(read_text(&path, None).unwrap(), shorter);
        assert_eq!(read_text(&path, Some(shorter.len())).unwrap(), shorter);
        assert_eq!(
            read_text(&path, Some(shorter.len() - 1))
                .unwrap_err()
                .kind(),
            io::ErrorKind::FileTooLarge
        );
        std::fs::write(&path, [0xff]).unwrap();
        assert_eq!(
            read_text(&path, Some(1)).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[cfg(unix)]
    #[test]
    fn local_documents_refuse_pipes_without_blocking() {
        let folder = tempfile::tempdir().unwrap();
        let pipe = folder.path().join("pipe.toml");
        nix::unistd::mkfifo(&pipe, nix::sys::stat::Mode::S_IRUSR).unwrap();
        assert_eq!(
            read_text(&pipe, Some(512)).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(write_text(&pipe, "text").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn local_document_save_replaces_the_file_after_staging() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("document.toml");
        let selected = folder.path().join("selected.toml");
        std::fs::write(&path, "previous text").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        symlink(&path, &selected).unwrap();
        let mut previous = File::open(&path).unwrap();

        write_text(&selected, "new text").unwrap();

        let mut previous_text = String::new();
        previous.read_to_string(&mut previous_text).unwrap();
        assert_eq!(previous_text, "previous text");
        assert!(selected.is_symlink());
        assert_eq!(std::fs::read_to_string(&selected).unwrap(), "new text");
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }
}
