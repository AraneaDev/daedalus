use crate::file_read::{open_relative, open_workspace_path};
use daedalus_proto::{
    ProtoError,
    machine_file::{CHUNK, LIMIT, MAX_EDITS, Operation, Replacement, Reply, Request},
};
use nix::{
    errno::Errno,
    fcntl::{AtFlags, OFlag, openat, renameat},
    sys::stat::{Mode, mkdirat},
    unistd::{UnlinkatFlags, linkat, unlinkat},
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
    super::machine_policy::load(state, ".files.json", 64 * 1024).ok_or_else(denied)
}

enum Access {
    Read,
    Edit,
    Create { parents: bool },
}

// Hold the descriptor for the whole transaction so a replaced directory's
// inode can't be recycled between begin and commit.
struct Destination {
    dir: File,
    missing: PathBuf,
}

impl Destination {
    fn check(&self, original: &File, missing: &Path) -> Result<(), ProtoError> {
        let identity = |file: &File| file.metadata().map(|m| (m.dev(), m.ino())).map_err(io);
        if self.missing != missing || identity(&self.dir)? != identity(original)? {
            return Err(denied());
        }
        Ok(())
    }

    fn create_parents(&self) -> Result<File, ProtoError> {
        let mut dir = self.dir.try_clone().map_err(io)?;
        for name in self.missing.iter() {
            // EEXIST here also means the checked path changed.
            mkdirat(&dir, name, Mode::S_IRWXU).map_err(|_| denied())?;
            dir = open_relative(dir, Path::new(name), true)?;
        }
        Ok(dir)
    }
}

fn directory(
    state: &Path,
    machine: &str,
    path: &Path,
    access: Access,
) -> Result<Destination, ProtoError> {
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
    let allowed =
        |root: &PathBuf| valid(root) && parent.starts_with(root) && !state.starts_with(root);
    if matches!(access, Access::Read | Access::Edit) && !grants.read.iter().any(allowed) {
        return Err(denied());
    }
    if !matches!(access, Access::Read) {
        let root = grants
            .write
            .iter()
            .filter(|r| allowed(r))
            .max_by_key(|r| r.components().count())
            .ok_or_else(denied)?;
        if matches!(access, Access::Create { parents: true }) {
            // The grant itself must already exist. Only ENOENT below it
            // permits creating directories, and only after a valid commit.
            let mut dir = open_workspace_path(root, Path::new(""), true)?;
            let mut parts = parent
                .strip_prefix(root)
                .map_err(|_| denied())?
                .components();
            let flags = OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC | OFlag::O_RDONLY;
            while let Some(part) = parts.next() {
                match openat(&dir, part.as_os_str(), flags, Mode::empty()) {
                    Ok(fd) => dir = File::from(fd),
                    Err(Errno::ENOENT) => {
                        return Ok(Destination {
                            dir,
                            missing: Path::new(part.as_os_str()).join(parts.as_path()),
                        });
                    }
                    Err(_) => return Err(denied()),
                }
            }
            return Ok(Destination {
                dir,
                missing: PathBuf::new(),
            });
        }
    }
    Ok(Destination {
        dir: open_workspace_path(parent, Path::new(""), true)?,
        missing: PathBuf::new(),
    })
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
    pub(super) pane: Option<daedalus_proto::PaneId>,
    destination: Destination,
    machine: String,
    path: PathBuf,
    expected: Option<String>,
    bytes: Vec<u8>,
}

fn replacements(
    bytes: Vec<u8>,
    expected: &str,
    edits: Vec<Replacement>,
) -> Result<Vec<u8>, ProtoError> {
    if revision(&bytes) != expected {
        return Err(invalid("File revision changed."));
    }
    if edits.is_empty() || edits.len() > MAX_EDITS {
        return Err(invalid("Invalid number of edits."));
    }
    let mut text = String::from_utf8(bytes).map_err(|_| invalid("Expected UTF-8 text."))?;
    for Replacement { old, new } in edits {
        if old.is_empty() {
            return Err(invalid("Empty search text."));
        }
        let start = text
            .find(&old)
            .ok_or_else(|| invalid("Search text not found."))?;
        // find and rfind also catch overlapping matches.
        if text.rfind(&old) != Some(start) {
            return Err(invalid("Search text is ambiguous."));
        }
        if text.len() - old.len() + new.len() > LIMIT {
            return Err(invalid("File exceeds 2 MiB."));
        }
        text.replace_range(start..start + old.len(), &new);
    }
    Ok(text.into_bytes())
}

fn write_access(expected: Option<&str>, parents: bool) -> Access {
    if expected.is_some() {
        Access::Edit
    } else {
        Access::Create { parents }
    }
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
    if path.contains('\0') || path.ends_with('/') || path.ends_with("/.") {
        return Err(denied());
    }
    let path = PathBuf::from(path);
    let name = Path::new(path.file_name().ok_or_else(denied)?);
    let begin = |expected: Option<String>, parents| {
        let destination = directory(
            state,
            &machine,
            &path,
            write_access(expected.as_deref(), parents),
        )?;
        if expected
            .as_ref()
            .is_some_and(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(invalid("Invalid revision."));
        }
        Ok(Upload {
            deadline: Instant::now() + Duration::from_secs(60),
            pane: None,
            destination,
            machine: machine.clone(),
            path: path.clone(),
            expected,
            bytes: Vec::new(),
        })
    };
    let mut upload = match operation {
        Operation::Read => {
            let destination = directory(state, &machine, &path, Access::Read)?;
            let bytes = content(&destination.dir, name)?;
            return Ok((
                Reply::Content {
                    revision: revision(&bytes),
                    bytes,
                },
                None,
            ));
        }
        Operation::Begin { revision } => return Ok((Reply::Ready, Some(begin(revision, false)?))),
        Operation::BeginCreate { parents } => {
            return Ok((Reply::Ready, Some(begin(None, parents)?)));
        }
        Operation::Replace { revision, edits } => {
            let mut upload = begin(Some(revision.clone()), false)?;
            upload.bytes = replacements(content(&upload.destination.dir, name)?, &revision, edits)?;
            return publish(state, name, &upload);
        }
        _ => pending
            .filter(|u| u.machine == machine && u.path == path && u.deadline > Instant::now())
            .ok_or_else(denied)?,
    };
    let access = write_access(
        upload.expected.as_deref(),
        !upload.destination.missing.as_os_str().is_empty(),
    );
    let current = directory(state, &machine, &path, access)?;
    current.check(&upload.destination.dir, &upload.destination.missing)?;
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
            publish(state, name, &upload)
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

fn publish(
    state: &Path,
    name: &Path,
    upload: &Upload,
) -> Result<(Reply, Option<Upload>), ProtoError> {
    let dir = upload.destination.create_parents()?;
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
    let written = Reply::Written {
        revision: revision(&upload.bytes),
    };
    let _guard = COMMIT.lock().map_err(|_| denied())?;
    let current = directory(
        state,
        &upload.machine,
        &upload.path,
        write_access(upload.expected.as_deref(), false),
    )?;
    current.check(&dir, Path::new(""))?;
    if upload.deadline <= Instant::now() {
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
    Ok((written, None))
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
    #[test]
    fn granted_file_transaction_ordered_edits_are_atomic() {
        let f = Fixture::new();
        let data = f.root.join("data");
        let initial = "start aaa";
        fs::write(&data, initial).unwrap();
        let edit = |old: &str, new: &str| Replacement {
            old: old.into(),
            new: new.into(),
        };
        let request = |next: &str| Replace {
            revision: revision(initial.as_bytes()),
            edits: vec![edit("start", "α"), edit(next, "β")],
        };
        for (read, write) in [(true, false), (false, true)] {
            f.grant(read, write);
            assert!(f.run(request("α"), None).is_err());
        }
        f.grant(true, true);
        for old in ["absent", "a", "aa", ""] {
            assert!(f.run(request(old), None).is_err());
            assert_eq!(fs::read_to_string(&data).unwrap(), initial);
        }
        let (reply, pending) = f.run(request("α"), None).unwrap();
        assert_eq!(
            reply,
            Reply::Written {
                revision: revision("β aaa".as_bytes())
            }
        );
        assert!(pending.is_none());
        assert!(
            f.run(
                Replace {
                    revision: revision(initial.as_bytes()),
                    edits: vec![edit("β", "stale")],
                },
                None
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(&data).unwrap(), "β aaa");
        assert_eq!(fs::read_dir(f.root).unwrap().count(), 1);
    }

    #[test]
    fn granted_file_transaction_edit_limits() {
        let f = Fixture::new();
        let data = f.root.join("data");
        let unchanged = |bytes: &[u8], edits| {
            fs::write(&data, bytes).unwrap();
            assert!(
                f.run(
                    Replace {
                        revision: revision(bytes),
                        edits
                    },
                    None
                )
                .is_err()
            );
            assert_eq!(fs::read(&data).unwrap(), bytes);
        };
        let edit = Replacement {
            old: "a".into(),
            new: "a".into(),
        };
        unchanged(b"a", vec![]);
        unchanged(b"a", vec![edit.clone(); MAX_EDITS + 1]);
        unchanged(&[b'a', 255], vec![edit]);
        unchanged(
            b"a",
            vec![Replacement {
                old: "a".into(),
                new: "b".repeat(LIMIT + 1),
            }],
        );
    }

    #[test]
    fn granted_file_transaction_explicit_parents_only_on_valid_commit() {
        let f = Fixture::new();
        f.grant(false, true);
        let target = f.root.join("sub/nested/data");
        let run = |op, pending| {
            let mut request = f.request(op);
            request.path = target.to_str().unwrap().into();
            execute(&f.state, request, pending)
        };
        let begin = || BeginCreate { parents: true };
        let upload = || {
            let pending = run(begin(), None).unwrap().1;
            run(
                Append {
                    offset: 0,
                    bytes: vec![0, 255],
                },
                pending,
            )
            .unwrap()
            .1
        };
        assert!(run(BeginCreate { parents: false }, None).is_err());
        assert!(run(Begin { revision: None }, None).is_err());
        drop(upload());
        assert!(run(Commit { length: 1 }, upload()).is_err());
        let pending = upload();
        f.grant(true, false);
        assert!(run(Commit { length: 2 }, pending).is_err());
        assert!(!f.root.join("sub").exists());
        f.grant(false, true);
        run(Commit { length: 2 }, upload()).unwrap();
        assert!(run(Commit { length: 0 }, run(begin(), None).unwrap().1).is_err());
        assert_eq!(fs::read(&target).unwrap(), [0, 255]);
        fs::rename(&f.root, f.root.with_file_name("previous")).unwrap();
        assert!(run(begin(), None).is_err());
        assert!(!f.root.exists());
    }

    #[test]
    fn granted_file_transaction_parent_swaps() {
        let f = Fixture::new();
        let pending = f.upload(None);
        let old = f.root.with_file_name("old");
        fs::rename(&f.root, &old).unwrap();
        fs::create_dir(&f.root).unwrap();
        assert!(f.run(Commit { length: 3 }, pending).is_err());
        assert!(!f.root.join("data").exists());
        assert!(!old.join("data").exists());

        let run = |operation, pending| {
            let mut request = f.request(operation);
            request.path = f.root.join("alias/sub/data").to_str().unwrap().into();
            execute(&f.state, request, pending)
        };
        let pending = run(BeginCreate { parents: true }, None).unwrap().1;
        symlink(&old, f.root.join("alias")).unwrap();
        assert!(run(Commit { length: 0 }, pending).is_err());
        assert!(!old.join("sub").exists());
    }
}
