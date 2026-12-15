use super::Registry;
use base64::prelude::*;
use daedalus_proto::{PaneId, ProtoError, WorkspaceId};
use std::fs;
use std::io::{self, Cursor, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;

const MAX_BYTES: usize = 1024 * 1024;
static DECODERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

fn decode_png(png: &str) -> Result<Vec<u8>, ProtoError> {
    let invalid = || ProtoError::InvalidRequest("Choose a valid PNG of at most 1 MiB.".into());
    if png.len() > MAX_BYTES.div_ceil(3) * 4 {
        return Err(invalid());
    }
    let bytes = BASE64_STANDARD.decode(png).map_err(|_| invalid())?;
    // The pixel decoder can finish before the mandatory end chunk.
    if bytes.len() > MAX_BYTES || !bytes.ends_with(b"\0\0\0\0IEND\xaeB`\x82") {
        return Err(invalid());
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(&bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(|_| invalid())?;
    Ok(bytes)
}

fn paste_text(path: &Path) -> Result<String, ProtoError> {
    let invalid = || ProtoError::InvalidRequest("The image path cannot be pasted safely.".into());
    let path = path
        .to_str()
        .filter(|s| s.chars().all(crate::recovery::plain))
        .ok_or_else(invalid)?;
    if path
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c))
    {
        return Ok(path.to_owned());
    }
    #[cfg(windows)]
    {
        // Both cmd.exe and PowerShell can expand variables inside double quotes.
        if path.contains(['"', '$', '%', '!', '`']) {
            return Err(invalid());
        }
        Ok(format!(r#""{path}""#))
    }
    #[cfg(not(windows))]
    Ok(format!("'{}'", path.replace('\'', "'\\''")))
}

// Remove incomplete transfers even if the request disappears during blocking I/O.
struct Upload {
    path: PathBuf,
    text: String,
    keep: bool,
}

impl Drop for Upload {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn save(directory: &Path, bytes: &[u8]) -> Result<Upload, ProtoError> {
    #[cfg(unix)]
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
    let failed = |e: io::Error| ProtoError::IoError(format!("Cannot save terminal image: {e}"));
    #[cfg(unix)]
    let created = fs::DirBuilder::new().mode(0o700).create(directory);
    #[cfg(not(unix))]
    let created = fs::create_dir(directory);
    if let Err(e) = created
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(failed(e));
    }
    let meta = fs::symlink_metadata(directory).map_err(failed)?;
    if !meta.is_dir() {
        return Err(ProtoError::IoError("Invalid image directory.".into()));
    }
    #[cfg(unix)]
    if meta.mode() & 0o077 != 0 || meta.uid() != nix::unistd::Uid::effective().as_raw() {
        return Err(ProtoError::IoError(
            "Image directory is not private.".into(),
        ));
    }
    let path = std::path::absolute(directory)
        .map_err(failed)?
        .join(format!("{}.png", Uuid::new_v4()));
    let text = paste_text(&path)?;
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(failed)?;
    let upload = Upload {
        path,
        text,
        keep: false,
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    written.map_err(failed)?;
    Ok(upload)
}

impl Registry {
    pub(crate) async fn paste_image(
        &self,
        id: WorkspaceId,
        pane: PaneId,
        png: String,
    ) -> Result<(), ProtoError> {
        self.live_terminal(id, pane).await?;
        let directory = self
            .state_store
            .as_ref()
            .and_then(|s| s.path().parent())
            .ok_or_else(|| {
                ProtoError::IoError("Image paste requires private daemon storage.".into())
            })?
            .join("terminal-images");
        let permit = DECODERS
            .acquire()
            .await
            .map_err(|e| ProtoError::Internal(e.to_string()))?;
        let mut upload = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            save(&directory, &decode_png(&png)?)
        })
        .await
        .map_err(|e| ProtoError::Internal(e.to_string()))??;
        // Recheck identity after transfer. Never follow a replacement or focus change.
        let lifecycle = self.lock_workspace_lifecycle(id).await?;
        let (handle, ..) = self.live_terminal(id, pane).await?;
        let path = std::mem::take(&mut upload.text).into_bytes();
        let reply = handle.queue_paste(path, false, true).await?;
        drop(lifecycle);
        // Once dispatched the write can outlive a disconnected client. Retain the
        // file exactly when the writer succeeds, even if the caller stops waiting.
        tokio::spawn(async move {
            let result = reply.await.map_err(|_| ProtoError::PaneNotFound(pane))?;
            upload.keep = result.is_ok();
            drop(upload);
            result
        })
        .await
        .map_err(|e| ProtoError::Internal(e.to_string()))?
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn cancelled_uploads_leave_no_files_and_only_private_storage_is_used() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("terminal-images");
        let upload = save(&directory, b"example").unwrap();
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&directory), 0o700);
        assert_eq!(mode(&upload.path), 0o600);
        let another = save(&directory, b"example").unwrap();
        assert_ne!(upload.path, another.path);
        drop((upload, another));
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);
        let alias = root.path().join("alias");
        symlink(&directory, &alias).unwrap();
        assert!(save(&alias, b"example").is_err());
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(save(&directory, b"example").is_err());
    }

    #[test]
    fn path_is_one_shell_word_and_cannot_contain_terminal_controls() {
        assert_eq!(
            paste_text(Path::new("/a b/$USER/o'k")).unwrap(),
            r"'/a b/$USER/o'\''k'"
        );
        assert!(paste_text(Path::new("/a\rb")).is_err());
        assert!(paste_text(Path::new("/a\x1bb")).is_err());
    }
}
