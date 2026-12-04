use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

const REPO_CONFIG_LIMIT: usize = 2 * 1024 * 1024;

pub(crate) fn open_regular_file(path: &Path) -> io::Result<File> {
    let require_regular = |metadata: fs::Metadata| {
        if metadata.is_file() {
            Ok(())
        } else {
            Err(io::Error::new(
                ErrorKind::InvalidData,
                format!("Expected a regular file: {}", path.display()),
            ))
        }
    };
    require_regular(fs::metadata(path)?)?;
    let mut options = OpenOptions::new();
    options.read(true);
    // The path can change between the metadata check and open.
    #[cfg(unix)]
    options.custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_NOCTTY);
    let file = options.open(path)?;
    require_regular(file.metadata()?)?;
    Ok(file)
}

pub(crate) fn read_repo_config(path: &Path) -> io::Result<String> {
    let file = open_regular_file(path)?;
    let mut bytes = Vec::new();
    file.take(REPO_CONFIG_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > REPO_CONFIG_LIMIT {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "Repository configuration exceeds the 2 MiB limit.",
        ));
    }
    String::from_utf8(bytes).map_err(|error| io::Error::new(ErrorKind::InvalidData, error))
}
