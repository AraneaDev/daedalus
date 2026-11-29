//! Local TOML transport for the sharing controls and approved client requests.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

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
    let mut file = file_options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    require_regular_file(&file)?;
    file.write_all(text.as_bytes())?;
    file.set_len(text.len() as u64)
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
    }
}
