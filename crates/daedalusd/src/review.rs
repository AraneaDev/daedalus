//! Workspace browsing and explicit Git review. No path supplied by a client or a terminal
//! is used as the root of a filesystem operation.
use crate::file_read::open_workspace_path;
use daedalus_proto::{
    ProtoError,
    actions_v2::{FileEntry, FileKind, FilePage, FilePreview},
};
use nix::{
    dir::Dir,
    fcntl::AtFlags,
    sys::stat::{SFlag, fstatat},
};
use std::{io::Read, path::Path};

pub(crate) mod changes;
pub(crate) mod commit;

const PAGE_SIZE: usize = 200;
const TEXT_LIMIT: usize = 256 * 1024;

fn io(error: impl std::fmt::Display) -> ProtoError {
    ProtoError::IoError(error.to_string())
}

pub(crate) fn list_files(
    root: &Path,
    cwd: Option<&Path>,
    relative: Option<&str>,
    offset: usize,
) -> Result<FilePage, ProtoError> {
    let open = |path: &str| open_workspace_path(root, Path::new(path), true);
    let (relative, fallback, folder) = if let Some(path) = relative {
        (path, false, open(path)?)
    } else if let Some(path) = cwd
        .and_then(|cwd| cwd.strip_prefix(root).ok())
        .and_then(Path::to_str)
        && let Ok(folder) = open(path)
    {
        (path, false, folder)
    } else {
        ("", true, open("")?)
    };
    let mut dir = Dir::from_fd(folder.try_clone().map_err(io)?.into()).map_err(io)?;
    // Preserve filesystem order across pages without materializing a whole
    // directory. Skip unrepresentable names instead of aliasing them with U+FFFD.
    let mut entries = Vec::with_capacity(PAGE_SIZE);
    let mut next_offset = None;
    let mut index = 0;
    for entry in dir.iter() {
        let entry = entry.map_err(io)?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if matches!(name, "." | "..") {
            continue;
        }
        index += 1;
        if index <= offset {
            continue;
        }
        if entries.len() == PAGE_SIZE {
            next_offset = Some(index - 1);
            break;
        }
        let stat = match fstatat(&folder, name, AtFlags::AT_SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(nix::errno::Errno::ENOENT) => continue,
            Err(error) => return Err(io(error)),
        };
        let kind = match SFlag::from_bits_truncate(stat.st_mode) & SFlag::S_IFMT {
            SFlag::S_IFREG => FileKind::File,
            SFlag::S_IFDIR => FileKind::Directory,
            SFlag::S_IFLNK => FileKind::Symlink,
            _ => FileKind::Other,
        };
        entries.push(FileEntry {
            name: name.into(),
            kind,
            size: stat.st_size.max(0) as u64,
        });
    }
    Ok(FilePage {
        relative: relative.into(),
        fallback,
        entries,
        next_offset,
    })
}

pub(crate) fn preview(root: &Path, relative: &str) -> Result<FilePreview, ProtoError> {
    let file = open_workspace_path(root, Path::new(relative), false)?;
    preview_file(file)
}

fn preview_file(file: std::fs::File) -> Result<FilePreview, ProtoError> {
    let size = file.metadata().map_err(io)?.len();
    let mut bytes = Vec::new();
    file.take(TEXT_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    Ok(text_preview(bytes, size))
}

fn text_preview(mut bytes: Vec<u8>, size: u64) -> FilePreview {
    let truncated = bytes.len() > TEXT_LIMIT;
    bytes.truncate(TEXT_LIMIT);
    let text = if bytes.contains(&0) {
        None
    } else {
        match String::from_utf8(bytes) {
            Ok(text) => Some(text),
            Err(error) if truncated && error.utf8_error().error_len().is_none() => {
                // A code point split by the preview cap is still text.
                let end = error.utf8_error().valid_up_to();
                Some(String::from_utf8_lossy(&error.as_bytes()[..end]).into_owned())
            }
            Err(_) => None,
        }
    };
    FilePreview {
        text,
        truncated,
        size,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use daedalus_proto::ProtoError;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn phase_01_preview_denies_escape() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret"), "private").unwrap();
        symlink(outside.path(), root.path().join("link")).unwrap();
        symlink(outside.path().join("secret"), root.path().join("file")).unwrap();
        let canonical = root.path().canonicalize().unwrap();
        nix::unistd::mkfifo(&canonical.join("fifo"), nix::sys::stat::Mode::S_IRUSR).unwrap();
        assert!(super::list_files(&canonical, None, Some("link"), 0).is_err());
        for relative in [
            "link/secret",
            "file",
            "../secret",
            "/etc/passwd",
            "fifo",
            "",
            ".",
        ] {
            assert!(matches!(
                super::preview(&canonical, relative),
                Err(ProtoError::Unauthorized(_))
            ));
        }
    }

    #[test]
    fn phase_01_files_use_relative_cwd_fallback_and_pages() {
        let root = tempfile::tempdir().unwrap();
        let canonical = root.path().canonicalize().unwrap();
        let cwd = canonical.join("sub dir");
        fs::create_dir(&cwd).unwrap();
        for n in 0..201 {
            fs::write(cwd.join(format!("file {n}")), "ok").unwrap();
        }
        let first = super::list_files(&canonical, Some(&cwd), None, 0).unwrap();
        assert!(!first.fallback);
        assert_eq!(first.relative, "sub dir");
        assert_eq!(first.next_offset, Some(200));
        assert_eq!(first.entries.len(), 200);
        let last = super::list_files(&canonical, None, Some(&first.relative), 200).unwrap();
        assert_eq!(last.next_offset, None);
        assert_eq!(last.entries.len(), 1);
        assert!(!first.entries.contains(&last.entries[0]));
        assert_eq!(last.entries[0].size, 2);
        let page = super::list_files(&canonical, canonical.parent(), None, 0).unwrap();
        assert!(page.fallback);
        assert!(page.relative.is_empty());
        assert_eq!(page.entries[0].name, "sub dir");
        assert_eq!(page.entries[0].kind, super::FileKind::Directory);
    }

    #[test]
    fn phase_01_preview_caps_text_and_omits_binary() {
        let root = tempfile::tempdir().unwrap();
        let canonical = root.path().canonicalize().unwrap();
        let file = canonical.join("note");
        let text = "a".repeat(super::TEXT_LIMIT - 1);
        fs::write(&file, format!("{text}➡")).unwrap();
        let preview = super::preview(&canonical, "note").unwrap();
        assert!(preview.truncated);
        assert_eq!(preview.text, Some(text));
        fs::write(&file, vec![b'a'; super::TEXT_LIMIT]).unwrap();
        assert!(!super::preview(&canonical, "note").unwrap().truncated);
        for binary in [b"abc\x00", b"abc\xff"] {
            fs::write(&file, binary).unwrap();
            assert_eq!(super::preview(&canonical, "note").unwrap().text, None);
        }
    }
}
