//! Private, per-user window discovery for local captures. No daemon involvement.
use crate::transport::IpcStream;
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

pub const MAX_PNG: usize = 64 * 1024 * 1024;
pub const CAPTURE: u8 = 1;
pub const PROBE: u8 = 0;

// Bound queued writes on asynchronous named pipes, including stalled readers.
const CHUNK: usize = 64 * 1024;
pub async fn send_bytes(stream: &mut IpcStream, bytes: &[u8]) -> io::Result<()> {
    for chunk in bytes.chunks(CHUNK) {
        stream.write_all(chunk).await?;
        stream.flush().await?;
        if stream.read_u8().await? != 1 {
            return Err(io::Error::other("Capture cancelled"));
        }
    }
    Ok(())
}
pub async fn receive_bytes(stream: &mut IpcStream, bytes: &mut [u8]) -> io::Result<()> {
    for chunk in bytes.chunks_mut(CHUNK) {
        stream.read_exact(chunk).await?;
        stream.write_u8(1).await?;
    }
    Ok(())
}

fn private_directory() -> io::Result<PathBuf> {
    #[cfg(unix)]
    let path = {
        let preferred = crate::default_runtime_dir().join("frames");
        if preferred.as_os_str().len() + 37 > 100 {
            PathBuf::from("/tmp").join(format!("daedalus-frames-{}", nix::unistd::Uid::current()))
        } else {
            preferred
        }
    };
    #[cfg(windows)]
    let path = PathBuf::from(
        std::env::var_os("LOCALAPPDATA")
            .ok_or_else(|| io::Error::other("LOCALAPPDATA unavailable"))?,
    )
    .join("Daedalus/frames");
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&path)?;
    let meta = path.symlink_metadata()?;
    if !meta.is_dir() {
        return Err(io::Error::other("Invalid window directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != nix::unistd::Uid::current().as_raw() || meta.mode() & 0o077 != 0 {
            return Err(io::Error::other("Window directory must be private"));
        }
    }
    Ok(path)
}

pub struct Window {
    pub id: Uuid,
    pub pid: u32,
    directory: PathBuf,
    key: Uuid,
}

impl Window {
    pub fn new_window() -> io::Result<Self> {
        Ok(Self {
            id: Uuid::new_v4(),
            pid: std::process::id(),
            directory: private_directory()?,
            key: Uuid::new_v4(),
        })
    }
    fn marker(&self) -> PathBuf {
        self.directory.join(self.id.to_string())
    }
    pub fn endpoint(&self) -> PathBuf {
        self.directory.join(format!("{}.ipc", self.id.simple()))
    }
    pub fn publish(&self) -> io::Result<Registration> {
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new_in(&self.directory)?;
        write!(file, "{} {}", self.pid, self.key)?;
        file.persist_noclobber(self.marker())?;
        Ok(Registration(self.marker()))
    }
    fn load(path: &Path) -> Option<Self> {
        let id = Uuid::parse_str(path.file_name()?.to_str()?).ok()?;
        let info = path.symlink_metadata().ok()?;
        if !info.is_file() || info.len() > 80 {
            return None;
        }
        let data = fs::read_to_string(path).ok()?;
        let (pid, key) = data.split_once(' ')?;
        Some(Self {
            id,
            pid: pid.parse().ok()?,
            directory: path.parent()?.to_owned(),
            key: key.parse().ok()?,
        })
    }
    pub async fn request(&self, op: u8) -> io::Result<IpcStream> {
        let mut stream = IpcStream::connect(&self.endpoint()).await?;
        stream.write_all(self.key.as_bytes()).await?;
        stream.write_u8(op).await?;
        if stream.read_u8().await? != op {
            return Err(io::Error::other("Unexpected window response"));
        }
        Ok(stream)
    }
    pub async fn accept(&self, stream: &mut IpcStream) -> io::Result<u8> {
        let mut key = [0; 16];
        stream.read_exact(&mut key).await?;
        let op = stream.read_u8().await?;
        if &key != self.key.as_bytes() || !matches!(op, PROBE | CAPTURE) {
            return Err(io::Error::other("Invalid window request"));
        }
        stream.write_u8(op).await?;
        Ok(op)
    }
}

pub struct Registration(PathBuf);
impl Drop for Registration {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn windows() -> io::Result<Vec<Window>> {
    Ok(fs::read_dir(private_directory()?)?
        .filter_map(|entry| Window::load(&entry.ok()?.path()))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::IpcListener;

    #[tokio::test]
    async fn private_registration_requires_key_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let mut window = Window::new_window().unwrap();
        window.directory = dir.path().to_owned();
        let listener = IpcListener::bind(&window.endpoint()).await.unwrap();
        let guard = window.publish().unwrap();
        let mut client = Window::load(&window.marker()).unwrap();
        assert_eq!(client.id, window.id);
        assert_eq!(client.pid, std::process::id());
        let serve = |mut listener: IpcListener, window: Window| async move {
            let mut connection = listener.accept().await.unwrap();
            let response = window.accept(&mut connection).await;
            if response.is_ok() {
                send_bytes(&mut connection, &vec![42; CHUNK + 10])
                    .await
                    .unwrap();
            }
            (listener, window, response)
        };
        let ((listener, window, result), reply) = tokio::join!(serve(listener, window), async {
            let mut socket = client.request(PROBE).await?;
            let mut bytes = vec![0; CHUNK + 10];
            receive_bytes(&mut socket, &mut bytes).await?;
            assert!(bytes.iter().all(|b| *b == 42));
            Ok::<_, io::Error>(socket)
        });
        assert_eq!(result.unwrap(), PROBE);
        drop(reply.unwrap());
        client.key = Uuid::new_v4();
        let ((listener, window, result), reply) =
            tokio::join!(serve(listener, window), client.request(CAPTURE));
        assert!(result.is_err());
        assert!(reply.is_err());
        listener.cleanup();
        drop(guard);
        assert!(!window.marker().exists());
    }
}
