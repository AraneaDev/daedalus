use daedalus_proto::default_runtime_dir;
use daedalus_proto::transport::IpcEndpoint;
use nix::unistd::Uid;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf, absolute};

const MAX_PARENT_SYMLINKS: usize = 40;

pub(super) fn prepare_if_managed(
    runtime: &Path,
    rpc: &IpcEndpoint,
    events: Option<&Path>,
) -> io::Result<()> {
    let managed = default_runtime_dir();
    let managed_locations = directory_locations(&managed);
    let rpc_dir = match rpc {
        IpcEndpoint::Local(path) => path.parent(),
        IpcEndpoint::Tcp(_) => None,
    };
    let managed_paths: Vec<_> = [Some(runtime), rpc_dir, events.and_then(Path::parent)]
        .into_iter()
        .flatten()
        .filter(|path| {
            *path == managed
                || directory_locations(path)
                    .into_iter()
                    .flatten()
                    .any(|location| {
                        managed_locations
                            .iter()
                            .flatten()
                            .any(|managed| *managed == location)
                    })
        })
        .collect();
    if managed_paths.is_empty() {
        return Ok(());
    }
    let owner = Uid::effective().as_raw();
    prepare(&managed, owner)?;
    for alias in managed_paths.into_iter().filter(|path| *path != managed) {
        validate_ancestry(&absolute_directory(alias)?, owner, MAX_PARENT_SYMLINKS)?;
    }
    Ok(())
}

fn absolute_directory(path: &Path) -> io::Result<PathBuf> {
    // A bare socket filename has the current directory as its parent.
    absolute(if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    })
}

fn directory_locations(path: &Path) -> [Option<PathBuf>; 2] {
    let absolute = absolute_directory(path).ok();
    let resolved = absolute.as_ref().and_then(|path| path.canonicalize().ok());
    // Resolve the parent even when the managed leaf has yet to be created. Keeping
    // the leaf also identifies a managed entry whose type or target is invalid.
    let prospective =
        absolute.and_then(|path| Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?)));
    [resolved, prospective]
}

pub fn prepare(path: &Path, owner: u32) -> io::Result<()> {
    let path = absolute(path)?;
    let parent = path
        .parent()
        .ok_or_else(|| invalid_directory(&path, "expected a parent directory"))?;
    validate_ancestry(parent, owner, MAX_PARENT_SYMLINKS)?;

    match fs::DirBuilder::new().mode(0o700).create(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let metadata = fs::symlink_metadata(&path)?;
    let unusable_leaf = || {
        invalid_directory(
            &path,
            "expected a private directory owned by the daemon user. Stop any running daemon and move the existing path aside",
        )
    };
    if !metadata.is_dir() || metadata.uid() != owner {
        return Err(unusable_leaf());
    }
    let mode = metadata.mode() & 0o777;
    if mode & 0o022 != 0 {
        // Older daemons used the process umask. Tighten a writable legacy entry
        // only when other users cannot traverse its immediate parent.
        let parent = fs::metadata(parent)?;
        if parent.uid() != owner || parent.mode() & 0o011 != 0 {
            return Err(unusable_leaf());
        }
    }
    if mode != 0o700 {
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn validate_ancestry(path: &Path, owner: u32, links_remaining: usize) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        validate_ancestry(parent, owner, links_remaining)?;
    }

    let metadata = fs::symlink_metadata(path)?;
    if metadata.uid() != 0 && metadata.uid() != owner {
        return Err(invalid_directory(
            path,
            "expected ownership by root or the daemon user",
        ));
    }

    if metadata.is_symlink() {
        // Some platforms use trusted symlinks for system paths such as /tmp.
        if links_remaining == 0 {
            return Err(invalid_directory(
                path,
                "too many symbolic links in the parent path",
            ));
        }
        let target = fs::read_link(path)?;
        let resolved = path.with_file_name(target);
        return validate_ancestry(&resolved, owner, links_remaining - 1);
    }

    // In a sticky directory, ownership of the next component protects it
    // against replacement by other users.
    let mode = metadata.mode();
    if !metadata.is_dir() || (mode & 0o022 != 0 && mode & 0o1000 == 0) {
        return Err(invalid_directory(
            path,
            "expected a parent directory protected against modification by other users",
        ));
    }
    Ok(())
}

fn invalid_directory(path: &Path, reason: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "Invalid managed runtime directory {}: {reason}",
            path.display()
        ),
    )
}
