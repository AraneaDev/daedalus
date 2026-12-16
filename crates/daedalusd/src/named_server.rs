use daedalus_proto::NamedServer;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use uuid::Uuid;

/// Hold the namespace until graceful shutdown and listener cleanup have finished.
pub(crate) struct Instance {
    _lock: File,
    stop: PathBuf,
}

impl Instance {
    pub(crate) fn acquire(server: &NamedServer, launch: Option<Uuid>) -> io::Result<Self> {
        #[cfg(unix)]
        {
            let uid = nix::unistd::Uid::effective().as_raw();
            daedalusd::server::runtime_directory::prepare(
                &daedalus_proto::default_runtime_dir(),
                uid,
            )?;
            daedalusd::server::runtime_directory::prepare(&server.runtime_dir(), uid)?;
        }
        #[cfg(not(unix))]
        std::fs::create_dir_all(server.runtime_dir())?;
        server.check_runtime()?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(server.runtime_dir().join("instance.lock"))?;
        lock.try_lock().map_err(io::Error::from)?;
        let id = launch.unwrap_or_else(Uuid::new_v4);
        let mut instance = tempfile::NamedTempFile::new_in(server.runtime_dir())?;
        write!(instance, "{id}")?;
        instance.persist(server.runtime_dir().join("instance"))?;
        if !server.token_path().try_exists()? {
            let mut file = tempfile::NamedTempFile::new_in(server.runtime_dir())?;
            write!(file, "{}", Uuid::new_v4())?;
            file.persist_noclobber(server.token_path())?;
        }
        Ok(Self {
            _lock: lock,
            stop: server.stop_path(id),
        })
    }

    pub(crate) async fn wait(&self) {
        while !self.stop.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        let _ = std::fs::remove_file(&self.stop);
    }
}
