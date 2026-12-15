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

/// Resolve every component relative to an open directory. A concurrent rename
/// cannot redirect a subsequent open through a replacement symlink.
#[cfg(unix)]
pub(crate) fn open_workspace_path(
    root: &Path,
    relative: &Path,
    directory: bool,
) -> Result<File, daedalus_proto::ProtoError> {
    use daedalus_proto::ProtoError;
    let root = root
        .strip_prefix("/")
        .map_err(|_| ProtoError::Unauthorized("Workspace path denied".into()))?;
    // Refuse links in the canonical root even after registration.
    let anchor = File::open("/").map_err(|e| ProtoError::IoError(e.to_string()))?;
    let root = open_relative(anchor, root, true)?;
    open_relative(root, relative, directory)
}

/// Resolve a child below an already validated directory descriptor.
#[cfg(unix)]
pub(crate) fn open_relative(
    mut file: File,
    relative: &Path,
    directory: bool,
) -> Result<File, daedalus_proto::ProtoError> {
    use daedalus_proto::ProtoError;
    use nix::fcntl::{AtFlags, OFlag, openat};
    use nix::sys::stat::{Mode, SFlag, fstatat};
    use std::path::Component;

    let denied = || ProtoError::Unauthorized("Workspace path denied".into());
    let io = |error: io::Error| ProtoError::IoError(error.to_string());
    let flags = OFlag::O_RDONLY
        | OFlag::O_CLOEXEC
        | OFlag::O_NOFOLLOW
        | OFlag::O_NONBLOCK
        | OFlag::O_NOCTTY;
    if (!directory && relative.file_name().is_none()) || relative.as_os_str().len() > 4096 {
        return Err(denied());
    }
    let mut parts = relative.components().peekable();
    while let Some(part) = parts.next() {
        if part == Component::CurDir {
            continue;
        }
        let Component::Normal(name) = part else {
            return Err(denied());
        };
        let open_flags = if directory || parts.peek().is_some() {
            flags | OFlag::O_DIRECTORY
        } else {
            let stat = fstatat(&file, name, AtFlags::AT_SYMLINK_NOFOLLOW).map_err(|_| denied())?;
            if SFlag::from_bits_truncate(stat.st_mode) & SFlag::S_IFMT != SFlag::S_IFREG {
                return Err(denied());
            }
            flags
        };
        file = File::from(openat(&file, name, open_flags, Mode::empty()).map_err(|_| denied())?);
    }
    if !directory && !file.metadata().map_err(io)?.is_file() {
        return Err(denied());
    }
    Ok(file)
}
