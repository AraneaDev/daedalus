use super::{NamedServer, directory, machine, open};
use sha2::{Digest, Sha256};
use std::io::{self, Error, Read, Write};
use uuid::Uuid;

#[cfg(windows)]
mod windows;

const MAX_RECORD: u64 = 4096;

impl NamedServer {
    pub(super) fn owner_path(&self) -> std::path::PathBuf {
        self.runtime_dir().join("owner.token")
    }

    fn owner_binding(&self) -> io::Result<String> {
        directory(&self.runtime_dir())?;
        self.check_runtime()?;
        let mut hash = Sha256::new();
        hash.update(machine()?);
        hash.update(self.name());
        hash.update(self.token()?);
        Ok(super::finish(hash))
    }

    /// The CLI and daemon both use the credential on the selected machine.
    /// Rotation replaces the record in one step, without restarting the server.
    pub fn provision_owner(&self, rotate: bool) -> io::Result<()> {
        let _owner_lock = self.acquire_owner_lock()?;
        let binding = self.owner_binding()?;
        if rotate {
            self.owner_token()?;
        }
        let bytes = format!("{binding}:{}", Uuid::new_v4()).into_bytes();
        #[cfg(windows)]
        let bytes = windows::protect(&bytes, true)?;
        let mut file = tempfile::NamedTempFile::new_in(self.runtime_dir())?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        if rotate {
            file.persist(self.owner_path()).map_err(|e| e.error)?;
        } else {
            file.persist_noclobber(self.owner_path())
                .map_err(|e| e.error)?;
        }
        Ok(())
    }

    pub fn owner_token(&self) -> io::Result<String> {
        let binding = self.owner_binding()?;
        let file = open(&self.owner_path(), false, false)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if file.metadata()?.mode() & 0o077 != 0 {
                return Err(Error::other("owner credential must be private"));
            }
        }
        let mut bytes = Vec::new();
        file.take(MAX_RECORD + 1).read_to_end(&mut bytes)?;
        self.decode_owner(&bytes, &binding)
    }

    fn decode_owner(&self, bytes: &[u8], binding: &str) -> io::Result<String> {
        let invalid = || Error::other("invalid named owner credential");
        if bytes.is_empty() || bytes.len() as u64 > MAX_RECORD {
            return Err(invalid());
        }
        #[cfg(windows)]
        let plaintext = windows::protect(bytes, false)?;
        #[cfg(windows)]
        let bytes = plaintext.as_slice();
        let secret = std::str::from_utf8(bytes)
            .ok()
            .and_then(|record| record.strip_prefix(binding))
            .and_then(|suffix| suffix.strip_prefix(':'))
            .and_then(|value| Uuid::try_parse(value).ok())
            .ok_or_else(invalid)?;
        Ok(format!("downer.{secret}"))
    }

    pub(super) fn validate_owner_record(&self, bytes: &[u8]) -> io::Result<()> {
        self.decode_owner(bytes, &self.owner_binding()?).map(drop)
    }

    /// Check the connected endpoint before transmitting any owner credential.
    pub fn check_owner_peer(&self, stream: &crate::transport::IpcStream) -> io::Result<()> {
        use crate::transport::IpcStream;
        match stream {
            #[cfg(unix)]
            IpcStream::Unix(socket)
                if socket.peer_cred()?.uid() == nix::unistd::geteuid().as_raw() =>
            {
                Ok(())
            }
            #[cfg(windows)]
            IpcStream::NamedPipeClient(pipe) => windows::check_pipe(pipe),
            _ => Err(Error::other("expected a local daemon owned by this user")),
        }
    }
}
