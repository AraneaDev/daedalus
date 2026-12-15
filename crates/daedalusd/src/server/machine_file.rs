use crate::file_read::{open_relative, open_workspace_path};
use daedalus_proto::{
    ProtoError,
    machine_file::{CHUNK, LIMIT, Operation, Reply, Request},
};
use nix::{
    fcntl::{AtFlags, OFlag, openat, renameat},
    sys::stat::Mode,
    unistd::{Uid, UnlinkatFlags, linkat, unlinkat},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    sync::Mutex,
    time::Duration,
};
use tokio::time::Instant;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    machine: String,
    #[serde(default)]
    read: Vec<PathBuf>,
    #[serde(default)]
    write: Vec<PathBuf>,
}

pub(super) fn denied() -> ProtoError {
    ProtoError::Unauthorized("Machine file access denied.".into())
}
fn invalid(reason: &str) -> ProtoError {
    ProtoError::InvalidRequest(reason.into())
}
fn io(error: std::io::Error) -> ProtoError {
    ProtoError::IoError(error.to_string())
}

fn settings(state: &Path) -> Result<Settings, ProtoError> {
    const MAX: u64 = 64 * 1024;
    let parent = state.parent().ok_or_else(denied)?;
    let dir = open_workspace_path(parent, Path::new(""), true)?;
    let mut name = state.file_name().ok_or_else(denied)?.to_owned();
    name.push(".files.json");
    let file = open_relative(dir.try_clone().map_err(io)?, Path::new(&name), false)?;
    let meta = file.metadata().map_err(io)?;
    let folder = dir.metadata().map_err(io)?;
    let owner = Uid::effective().as_raw();
    if folder.uid() != owner
        || folder.mode() & 0o022 != 0
        || meta.uid() != owner
        || meta.mode() & 0o077 != 0
        || meta.nlink() != 1
        || meta.len() > MAX
    {
        return Err(denied());
    }
    let mut bytes = Vec::new();
    file.take(MAX + 1).read_to_end(&mut bytes).map_err(io)?;
    if bytes.len() as u64 > MAX {
        return Err(denied());
    }
    serde_json::from_slice(&bytes).map_err(|_| denied())
}

fn directory(
    state: &Path,
    machine: &str,
    path: &Path,
    read: bool,
    write: bool,
) -> Result<File, ProtoError> {
    let grants = settings(state)?;
    let valid = |p: &Path| {
        p.is_absolute()
            && p.components()
                .all(|c| matches!(c, Component::RootDir | Component::Normal(_)))
    };
    if machine.trim().is_empty()
        || grants.machine != machine
        || !valid(path)
        || path.as_os_str().len() > 4096
        || path.file_name().is_none()
    {
        return Err(denied());
    }
    let parent = path.parent().ok_or_else(denied)?;
    let allowed = |roots: &[PathBuf]| {
        roots
            .iter()
            .any(|root| valid(root) && parent.starts_with(root) && !state.starts_with(root))
    };
    if read && !allowed(&grants.read) || write && !allowed(&grants.write) {
        return Err(denied());
    }
    open_workspace_path(parent, Path::new(""), true)
}

fn revision(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut output = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(output, "{byte:02x}").expect("write string");
    }
    output
}

fn content(dir: &File, name: &Path) -> Result<Vec<u8>, ProtoError> {
    let file = open_relative(dir.try_clone().map_err(io)?, name, false)?;
    if file.metadata().map_err(io)?.nlink() != 1 {
        return Err(denied());
    }
    let mut bytes = Vec::new();
    file.take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() > LIMIT {
        return Err(invalid("File exceeds 2 MiB."));
    }
    Ok(bytes)
}

// One bounded buffer per connection. Disconnect, reauthentication, unrelated
// requests, timeout and failed chunks all discard the pending bytes.
pub(super) struct Upload {
    pub(super) deadline: Instant,
    machine: String,
    path: PathBuf,
    expected: Option<String>,
    bytes: Vec<u8>,
}

pub(super) fn execute(
    state: &Path,
    request: Request,
    pending: Option<Upload>,
) -> Result<(Reply, Option<Upload>), ProtoError> {
    let Request {
        machine,
        path,
        operation,
    } = request;
    let path = PathBuf::from(path);
    let name = Path::new(path.file_name().ok_or_else(denied)?);
    let mut upload = match operation {
        Operation::Read => {
            let dir = directory(state, &machine, &path, true, false)?;
            let bytes = content(&dir, name)?;
            return Ok((
                Reply::Content {
                    revision: revision(&bytes),
                    bytes,
                },
                None,
            ));
        }
        Operation::Begin { revision: expected } => {
            directory(state, &machine, &path, expected.is_some(), true)?;
            if expected
                .as_ref()
                .is_some_and(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return Err(invalid("Invalid revision."));
            }
            return Ok((
                Reply::Ready,
                Some(Upload {
                    deadline: Instant::now() + Duration::from_secs(60),
                    machine,
                    path,
                    expected,
                    bytes: Vec::new(),
                }),
            ));
        }
        _ => pending
            .filter(|u| u.machine == machine && u.path == path && u.deadline > Instant::now())
            .ok_or_else(denied)?,
    };
    let dir = directory(state, &machine, &path, upload.expected.is_some(), true)?;
    match operation {
        Operation::Append { offset, bytes }
            if offset == upload.bytes.len() as u64
                && !bytes.is_empty()
                && bytes.len() <= CHUNK
                && upload.bytes.len() + bytes.len() <= LIMIT =>
        {
            upload.bytes.extend_from_slice(&bytes);
            Ok((Reply::Ready, Some(upload)))
        }
        Operation::Commit { length } if length == upload.bytes.len() as u64 => {
            publish(state, dir, name, &upload)?;
            Ok((
                Reply::Written {
                    revision: revision(&upload.bytes),
                },
                None,
            ))
        }
        _ => Err(invalid("Invalid file transfer chunk or length.")),
    }
}

struct Temporary<'a>(&'a File, String);
impl Drop for Temporary<'_> {
    fn drop(&mut self) {
        let _ = unlinkat(self.0, self.1.as_str(), UnlinkatFlags::NoRemoveDir);
    }
}

fn publish(state: &Path, dir: File, name: &Path, upload: &Upload) -> Result<(), ProtoError> {
    // Serialize the final revision check and rename across daemon connections.
    static COMMIT: Mutex<()> = Mutex::new(());
    let tmp = format!(".daedalus-{}", uuid::Uuid::new_v4());
    let mut file = File::from(
        openat(
            &dir,
            tmp.as_str(),
            OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_WRONLY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::from_bits_truncate(0o600),
        )
        .map_err(|_| denied())?,
    );
    let tmp = Temporary(&dir, tmp);
    file.write_all(&upload.bytes).map_err(io)?;
    file.sync_all().map_err(io)?;
    let _guard = COMMIT.lock().map_err(|_| denied())?;
    let current = directory(
        state,
        &upload.machine,
        &upload.path,
        upload.expected.is_some(),
        true,
    )?
    .metadata()
    .map_err(io)?;
    let original = dir.metadata().map_err(io)?;
    if (current.dev(), current.ino()) != (original.dev(), original.ino())
        || upload.deadline <= Instant::now()
    {
        return Err(denied());
    }
    if let Some(expected) = &upload.expected {
        if revision(&content(&dir, name)?) != *expected {
            return Err(invalid("File revision changed."));
        }
        renameat(&dir, tmp.1.as_str(), &dir, name).map_err(|_| denied())?;
    } else {
        linkat(&dir, tmp.1.as_str(), &dir, name, AtFlags::empty())
            .map_err(|_| invalid("Cannot create file. Check destination and permissions."))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use Operation::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    struct Fixture {
        _dir: tempfile::TempDir,
        state: PathBuf,
        grants: PathBuf,
        root: PathBuf,
    }
    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let base = dir.path().canonicalize().unwrap();
            let root = base.join("files");
            let private = base.join("settings");
            fs::create_dir(&root).unwrap();
            fs::create_dir(&private).unwrap();
            fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).unwrap();
            let this = Self {
                state: private.join("state"),
                grants: private.join("state.files.json"),
                root,
                _dir: dir,
            };
            this.grant(true, true);
            this
        }
        fn grant(&self, read: bool, write: bool) {
            let paths = |enabled: bool| {
                if enabled {
                    vec![self.root.clone()]
                } else {
                    vec![]
                }
            };
            fs::write(
                &self.grants,
                serde_json::json!({"machine":"one","read":paths(read),"write":paths(write)})
                    .to_string(),
            )
            .unwrap();
            fs::set_permissions(&self.grants, fs::Permissions::from_mode(0o600)).unwrap();
        }
        fn request(&self, operation: Operation) -> Request {
            Request {
                machine: "one".into(),
                path: self.root.join("data").to_str().unwrap().into(),
                operation,
            }
        }
        fn run(
            &self,
            op: Operation,
            pending: Option<Upload>,
        ) -> Result<(Reply, Option<Upload>), ProtoError> {
            execute(&self.state, self.request(op), pending)
        }
        fn upload(&self, revision: Option<String>) -> Option<Upload> {
            let pending = self.run(Begin { revision }, None).unwrap().1;
            let pending = self
                .run(
                    Append {
                        offset: 0,
                        bytes: vec![0, 255],
                    },
                    pending,
                )
                .unwrap()
                .1;
            self.run(
                Append {
                    offset: 2,
                    bytes: vec![42],
                },
                pending,
            )
            .unwrap()
            .1
        }
    }

    #[test]
    fn separate_grants_identity_and_private_configuration() {
        let f = Fixture::new();
        fs::write(f.root.join("data"), "test").unwrap();
        f.grant(true, false);
        assert!(f.run(Read, None).is_ok());
        assert!(f.run(Begin { revision: None }, None).is_err());
        let mut req = f.request(Read);
        req.machine = "other".into();
        assert!(execute(&f.state, req, None).is_err());
        assert!(execute(&f.state.with_file_name("other"), f.request(Read), None).is_err());
        fs::set_permissions(&f.grants, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(f.run(Read, None).is_err());
        f.grant(false, true);
        assert!(f.run(Read, None).is_err());
        assert!(f.run(Begin { revision: None }, None).is_ok());
        assert!(
            f.run(
                Begin {
                    revision: Some(revision(b"test"))
                },
                None
            )
            .is_err()
        );
    }

    #[test]
    fn revocation_expiry_interruptions_and_invalid_chunks_leave_no_files() {
        let f = Fixture::new();
        drop(f.upload(None));
        let p = f.upload(None);
        f.grant(true, false);
        assert!(f.run(Commit { length: 3 }, p).is_err());
        f.grant(true, true);
        let mut p = f.upload(None).unwrap();
        p.deadline = Instant::now();
        assert!(f.run(Commit { length: 3 }, Some(p)).is_err());
        assert!(
            f.run(
                Append {
                    offset: 1,
                    bytes: vec![1]
                },
                f.upload(None)
            )
            .is_err()
        );
        assert!(
            f.run(
                Append {
                    offset: 3,
                    bytes: vec![1; CHUNK + 1]
                },
                f.upload(None)
            )
            .is_err()
        );
        let p = f.upload(None);
        fs::remove_file(&f.grants).unwrap();
        assert!(
            f.run(
                Append {
                    offset: 3,
                    bytes: vec![1]
                },
                p
            )
            .is_err()
        );
        assert_eq!(fs::read_dir(f.root).unwrap().count(), 0);
    }

    #[test]
    fn bounded_reads_create_only_and_stale_edits() {
        let f = Fixture::new();
        let data = f.root.join("data");
        let commit = || Commit { length: 3 };
        let (Reply::Written { revision: initial }, _) = f.run(commit(), f.upload(None)).unwrap()
        else {
            panic!()
        };
        assert_eq!(fs::read(&data).unwrap(), [0, 255, 42]);
        assert!(f.run(commit(), f.upload(None)).is_err());
        let p = f.upload(Some(initial));
        fs::write(&data, "updated").unwrap();
        assert!(f.run(commit(), p).is_err());
        assert_eq!(fs::read(&data).unwrap(), b"updated");
        f.run(commit(), f.upload(Some(revision(b"updated"))))
            .unwrap();
        assert_eq!(fs::read(&data).unwrap(), [0, 255, 42]);
        fs::write(&data, vec![0; LIMIT + 1]).unwrap();
        assert!(f.run(Read, None).is_err());
        assert_eq!(fs::read_dir(f.root).unwrap().count(), 1);
    }

    #[test]
    fn rejects_symlinks_traversal_and_hard_links() {
        let f = Fixture::new();
        let target = f.root.join("data");
        fs::write(&f.state, "outside").unwrap();
        symlink(&f.state, &target).unwrap();
        assert!(f.run(Read, None).is_err());
        assert!(
            f.run(Commit { length: 3 }, f.upload(Some(revision(b"outside"))))
                .is_err()
        );
        assert_eq!(fs::read(&f.state).unwrap(), b"outside");
        fs::remove_file(&target).unwrap();
        fs::hard_link(&f.state, &target).unwrap();
        assert!(f.run(Read, None).is_err());
        symlink(f.state.parent().unwrap(), f.root.join("alias")).unwrap();
        for path in ["alias/state", "../settings/state"] {
            let mut req = f.request(Read);
            req.path = f.root.join(path).to_str().unwrap().into();
            assert!(execute(&f.state, req, None).is_err());
        }
    }
}
