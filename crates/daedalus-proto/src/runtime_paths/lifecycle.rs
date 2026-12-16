mod owner;
use super::{NamedServer, current_user_tag, default_runtime_dir};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::{self, File, Metadata, OpenOptions, TryLockError};
use std::io::{self, Error, ErrorKind};
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct NamedServerPreview {
    pub name: String,
    pub machine: String,
    pub state_path: String,
    pub running: bool,
    pub digest: String,
}

fn finish(hash: Sha256) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(64);
    for byte in hash.finalize() {
        write!(result, "{byte:02x}").expect("write to string");
    }
    result
}

fn machine() -> io::Result<String> {
    #[cfg(unix)]
    let host = nix::unistd::gethostname().map_err(Error::from)?;
    #[cfg(not(unix))]
    let host =
        std::env::var_os("COMPUTERNAME").ok_or_else(|| Error::other("missing machine identity"))?;
    if host.is_empty() {
        return Err(Error::other("missing machine identity"));
    }
    let mut hash = Sha256::new();
    hash.update(host.as_encoded_bytes());
    hash.update([0]);
    hash.update(current_user_tag());
    #[cfg(target_os = "linux")]
    if let Ok(id) = fs::read("/etc/machine-id") {
        hash.update(id);
    }
    Ok(finish(hash))
}

fn metadata(path: &Path) -> io::Result<Option<Metadata>> {
    match path.symlink_metadata() {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
        Ok(meta) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err(Error::other("unexpected reparse point"));
                }
            }
            if meta.is_symlink() {
                return Err(Error::other("unexpected symlink in named server paths"));
            }
            Ok(Some(meta))
        }
    }
}

#[cfg(unix)]
fn trusted_directory(uid: u32, mode: u32, leaf: bool) -> bool {
    let owned = uid == nix::unistd::geteuid().as_raw() || (!leaf && uid == 0);
    let sticky_parent = !leaf && mode & 0o1000 != 0;
    owned && (sticky_parent || mode & 0o022 == 0)
}

// macOS uses root-owned aliases for its system temporary directories. Only
// resolve these fixed prefixes. Application paths still reject every link.
#[cfg(target_os = "macos")]
fn resolve_system_alias(path: &Path) -> io::Result<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    for (alias, expected) in [("/var", "/private/var"), ("/tmp", "/private/tmp")] {
        if let Ok(rest) = path.strip_prefix(alias) {
            let meta = fs::symlink_metadata(alias)?;
            if meta.is_symlink()
                && meta.uid() == 0
                && fs::canonicalize(alias)? == Path::new(expected)
            {
                return Ok(Path::new(expected).join(rest));
            }
        }
    }
    Ok(path.to_owned())
}

fn directory(path: &Path) -> io::Result<bool> {
    #[cfg(target_os = "macos")]
    let resolved = resolve_system_alias(path)?;
    #[cfg(target_os = "macos")]
    let path = resolved.as_path();
    if !path.is_absolute()
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(Error::other("expected an absolute named server path"));
    }
    for ancestor in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let Some(meta) = metadata(ancestor)? else {
            return Ok(false);
        };
        if !meta.is_dir() {
            return Err(Error::other("expected a named server directory"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if !trusted_directory(meta.uid(), meta.mode(), ancestor == path) {
                return Err(Error::other(
                    "unsafe named server directory ownership or permissions",
                ));
            }
        }
    }
    Ok(true)
}

fn check_file(meta: &Metadata) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != nix::unistd::geteuid().as_raw()
            || meta.nlink() != 1
            || meta.mode() & 0o022 != 0
        {
            return Err(Error::other("unsafe named server file"));
        }
    }
    if !meta.is_file() {
        return Err(Error::other("expected a regular named server file"));
    }
    Ok(())
}

fn identity(meta: &Metadata) -> io::Result<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(format!(
            "{}:{}:{}:{:?}",
            meta.dev(),
            meta.ino(),
            meta.len(),
            meta.modified()?
        ))
    }
    #[cfg(not(unix))]
    Ok(format!(
        "{:?}:{}:{:?}",
        meta.created()?,
        meta.len(),
        meta.modified()?
    ))
}

fn open(path: &Path, lock: bool, create: bool) -> io::Result<File> {
    if let Some(meta) = metadata(path)? {
        check_file(&meta)?;
    }
    let mut options = OpenOptions::new();
    options.read(true).write(lock).create(create);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    check_file(&file.metadata()?)?;
    Ok(file)
}

struct Review {
    preview: NamedServerPreview,
    locks: Vec<(PathBuf, File)>,
    files: Vec<(PathBuf, String)>,
}

impl Review {
    fn check_locks(&self) -> io::Result<()> {
        for (path, file) in &self.locks {
            if identity(&file.metadata()?)? != identity(&path.symlink_metadata()?)? {
                return Err(Error::other("named server lock changed"));
            }
        }
        Ok(())
    }

    fn remove(self) -> io::Result<()> {
        for (path, expected) in &self.files {
            self.check_locks()?;
            let parent = path.parent().unwrap();
            directory(parent)?;
            #[cfg(unix)]
            let dir = File::open(parent)?;
            let file = open(path, false, false)?;
            if identity(&file.metadata()?)? != *expected {
                return Err(Error::other("named server file changed"));
            }
            #[cfg(unix)]
            {
                use nix::fcntl::AtFlags;
                use nix::sys::stat::{fstat, fstatat};
                use nix::unistd::{UnlinkatFlags, unlinkat};
                let name = Path::new(path.file_name().unwrap());
                let stat = fstatat(&dir, name, AtFlags::AT_SYMLINK_NOFOLLOW)?;
                let opened = fstat(&file)?;
                if stat.st_dev != opened.st_dev || stat.st_ino != opened.st_ino {
                    return Err(Error::other("named server file replaced"));
                }
                unlinkat(&dir, name, UnlinkatFlags::NoRemoveDir)?;
            }
            #[cfg(not(unix))]
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

impl NamedServer {
    pub fn acquire_instance_lock(&self) -> io::Result<File> {
        let runtime = self.runtime_dir();
        directory(&runtime)?;
        directory(self.state_file_path().parent().unwrap())?;
        Self::acquire_lock(&runtime.join("instance.lock"))
    }

    // Held from the first credential read through publication or deletion. The
    // running daemon already holds instance.lock, so rotation needs its own lock.
    fn acquire_owner_lock(&self) -> io::Result<(PathBuf, File)> {
        let runtime = self.runtime_dir();
        directory(&runtime)?;
        self.check_runtime()?;
        let path = runtime.join("owner.lock");
        let file = Self::acquire_lock(&path)?;
        Ok((path, file))
    }

    fn acquire_lock(path: &Path) -> io::Result<File> {
        let file = open(path, true, true)?;
        file.try_lock().map_err(Error::from)?;
        if identity(&file.metadata()?)? != identity(&path.symlink_metadata()?)? {
            return Err(Error::other("named server lock changed"));
        }
        Ok(file)
    }

    pub fn inventory() -> io::Result<Vec<NamedServerPreview>> {
        let mut names = BTreeSet::new();
        for root in [default_runtime_dir(), Self::state_root()] {
            if !directory(&root)? {
                continue;
            }
            for entry in fs::read_dir(root)? {
                if let Some(name) = entry?
                    .file_name()
                    .to_str()
                    .and_then(|n| n.strip_prefix("server-"))
                    && Self::new(name).is_ok()
                {
                    names.insert(name.to_owned());
                }
            }
        }
        let mut previews = Vec::new();
        for name in names {
            // Isolate invalid entries. A direct preview or deletion still reports
            // the reason for refusing that particular name.
            if let Ok(Some(review)) = Self(name).review() {
                previews.push(review.preview);
            }
        }
        Ok(previews)
    }

    pub fn preview(&self) -> io::Result<NamedServerPreview> {
        Ok(self
            .review()?
            .ok_or_else(|| Error::other("unknown named server"))?
            .preview)
    }

    pub fn delete_stopped(&self, machine: &str, digest: &str) -> io::Result<()> {
        let mut review = self
            .review()?
            .ok_or_else(|| Error::other("unknown named server"))?;
        if review.preview.running
            || review.preview.machine != machine
            || review.preview.digest != digest
        {
            return Err(Error::other(
                "server running or review changed, preview again",
            ));
        }
        let runtime = self.runtime_dir();
        let lock = runtime.join("instance.lock");
        if !review.locks.iter().any(|(path, _)| path == &lock) {
            // Volatile runtime storage may be empty after reboot. Keep the durable
            // state lock held while recreating startup's lock, without credentials.
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.recursive(true).create(&runtime)?;
            self.check_runtime()?;
            let file = self.acquire_instance_lock()?;
            review.locks.push(self.acquire_owner_lock()?);
            if metadata(&runtime.join("instance"))?.is_some()
                || metadata(&self.token_path())?.is_some()
            {
                return Err(Error::other("named server restarted during deletion"));
            }
            review.locks.push((lock, file));
        }
        review.remove()
    }

    fn review(&self) -> io::Result<Option<Review>> {
        let state = self.state_file_path();
        let runtime = self.runtime_dir();
        let mut review = Review {
            preview: NamedServerPreview {
                machine: machine()?,
                name: self.name().to_owned(),
                state_path: state
                    .to_str()
                    .ok_or_else(|| Error::other("invalid state path"))?
                    .to_owned(),
                running: false,
                digest: String::new(),
            },
            files: Vec::new(),
            locks: Vec::new(),
        };
        let mut hash = Sha256::new();
        hash.update(serde_json::to_vec(&review.preview)?);
        hash.update(runtime.as_os_str().as_encoded_bytes());
        let root = state.parent().unwrap();
        let mut paths = BTreeSet::new();
        // Keep lock files in place. Removing a lock inode can split ownership
        // between a waiting startup and a new process opening the same name.
        for (dir, lock) in [
            (runtime.as_path(), "instance.lock"),
            (root, ".daedalus-daemon.lock"),
        ] {
            if !directory(dir)? {
                continue;
            }
            let path = dir.join(lock);
            if metadata(&path)?.is_none() {
                if lock == ".daedalus-daemon.lock" && metadata(&state)?.is_some()
                    || lock == "instance.lock"
                        && (metadata(&dir.join("instance"))?.is_some()
                            || metadata(&dir.join("token"))?.is_some())
                {
                    return Err(Error::other("missing named server lock"));
                }
                continue;
            }
            let file = open(&path, true, false)?;
            match file.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => {
                    review.preview.running = true;
                    return Ok(Some(review));
                }
                Err(TryLockError::Error(err)) => return Err(err),
            }
            hash.update(lock);
            hash.update(identity(&file.metadata()?)?);
            review.locks.push((path, file));
            if lock == "instance.lock" {
                review.locks.push(self.acquire_owner_lock()?);
                paths.insert(runtime.join("instance"));
                paths.insert(self.token_path());
                paths.insert(self.owner_path());
            } else {
                paths.insert(state.clone());
                paths.insert(root.join("agent-teams.json"));
                for sub in ["agent-bus", "workbench", "state.json.layouts"] {
                    let child = root.join(sub);
                    if !directory(&child)? {
                        continue;
                    }
                    for entry in fs::read_dir(child)? {
                        let path = entry?.path();
                        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                            continue;
                        };
                        let stem = name.strip_suffix(".json");
                        let owned = match sub {
                            "state.json.layouts" => {
                                name == "restore-next"
                                    || stem.is_some_and(|s| {
                                        s.parse::<u64>().is_ok_and(|n| n.to_string() == s)
                                    })
                            }
                            _ => {
                                (sub == "workbench" && name == "templates.json")
                                    || stem.is_some_and(|s| {
                                        Uuid::try_parse(s).is_ok_and(|id| id.to_string() == s)
                                    })
                            }
                        };
                        if owned {
                            paths.insert(path);
                        }
                    }
                }
            }
        }
        for path in paths {
            if metadata(&path)?.is_none() {
                continue;
            }
            let file = open(&path, false, false)?;
            let id = identity(&file.metadata()?)?;
            hash.update(serde_json::to_vec(&(&path, &id))?);
            let mut bytes = Vec::new();
            use std::io::Read;
            const MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;
            file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_FILE_BYTES {
                return Err(Error::other("named server file too large for safe review"));
            }
            if path == self.owner_path() {
                self.validate_owner_record(&bytes)?;
            } else if path == self.token_path() || path == runtime.join("instance") {
                Uuid::try_parse_ascii(&bytes)
                    .map_err(|_| Error::other("invalid named server identity"))?;
            } else if path.ends_with("restore-next") {
                std::str::from_utf8(&bytes)
                    .ok()
                    .and_then(|s| s.trim().parse::<u64>().ok())
                    .ok_or_else(|| Error::other("invalid restore marker"))?;
            } else {
                let value: serde_json::Value = serde_json::from_slice(&bytes)?;
                let recognized = if path == state {
                    value["version"] == 1 && value["workspaces"].is_array()
                } else if path.ends_with("agent-teams.json") {
                    value["shapes"].is_array() && value["worktrees"].is_object()
                } else if path.starts_with(root.join("agent-bus")) {
                    value["participants"].is_object() && value["events"].is_array()
                } else if path.starts_with(root.join("state.json.layouts")) {
                    value["version"].is_u64()
                        && value["workspaces"].is_array()
                        && value["project_order"].is_array()
                } else if path.ends_with("templates.json") {
                    value["revision"].is_u64() && value["templates"].is_array()
                } else {
                    value["revision"].is_u64() && value["document"].is_object()
                };
                if !recognized {
                    return Err(Error::other("unknown named server state format"));
                }
            }
            hash.update(Sha256::digest(&bytes));
            review.files.push((path, id));
        }
        if review.files.is_empty() {
            return Ok(None);
        }
        review.check_locks()?;
        review.preview.digest = finish(hash);
        Ok(Some(review))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn stopped_server_delete_requires_trusted_sticky_ancestors() {
        let owner = nix::unistd::geteuid().as_raw();
        let other = if owner == 1 { 2 } else { 1 };
        assert!(trusted_directory(0, 0o1777, false));
        assert!(trusted_directory(owner, 0o1777, false));
        assert!(!trusted_directory(other, 0o1777, false));
        assert!(!trusted_directory(owner, 0o1777, true));
        assert!(!trusted_directory(owner, 0o777, false));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn stopped_server_delete_resolves_only_macos_system_aliases() {
        for (alias, expected) in [
            ("/var/folders", "/private/var/folders"),
            ("/tmp", "/private/tmp"),
        ] {
            assert_eq!(
                resolve_system_alias(Path::new(alias)).unwrap(),
                Path::new(expected)
            );
        }
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let link = temp.path().join("server-blue");
        std::os::unix::fs::symlink(temp.path(), &link).unwrap();
        assert!(directory(temp.path()).unwrap());
        assert!(directory(&link).is_err());
    }
}
