//! Read a single checkout, pinned to the focused pane and workspace.
use super::{TEXT_LIMIT, io, open_workspace_path};
use crate::file_read::open_relative;
use crate::process::tree::ProcessTree;
use daedalus_proto::{
    ProtoError,
    actions_v2::{ChangeSet, ChangedPath, DiffSection, FilePreview, LineCounts},
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::File,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command};

const LIST_LIMIT: usize = 1024 * 1024;
const ENTRY_LIMIT: usize = 10_000;
const DIFF: &[&str] = &[
    "diff",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--find-renames",
    "--submodule=short",
];

fn invalid(message: &str) -> ProtoError {
    ProtoError::InvalidRequest(message.into())
}
fn malformed() -> ProtoError {
    invalid("Git returned an unsupported status or path. Paths must be UTF-8.")
}
fn denied() -> ProtoError {
    ProtoError::Unauthorized("Choose a terminal in a Git checkout inside this workspace.".into())
}

// Kill the whole command on timeout or excess output. No lossy UTF-8
// conversion here, since two paths could otherwise become the same choice.
pub(super) fn command(root: &File) -> Result<Command, ProtoError> {
    let mut command = Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(name);
        }
    }
    let directory = root.try_clone().map_err(io)?;
    // SAFETY: the descriptor is owned by the closure and fchdir is
    // async-signal-safe. No path is resolved again between fork and exec.
    unsafe {
        command.pre_exec(move || nix::unistd::fchdir(&directory).map_err(Into::into));
    }
    command
        .args([
            "--no-pager",
            "--literal-pathspecs",
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    Ok(command)
}

async fn git(root: &File, args: &[&str], limit: usize) -> Result<Vec<u8>, ProtoError> {
    let mut command = command(root)?;
    command.args(["-c", "core.hooksPath=/dev/null"]).args(args);
    let (mut child, tree) = ProcessTree::spawn(&mut command).await.map_err(io)?;
    tokio::time::timeout(Duration::from_secs(5), async move {
        let mut bytes = Vec::new();
        child
            .stdout
            .take()
            .unwrap()
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(io)?;
        if bytes.len() <= limit {
            let status = child.wait().await.map_err(io)?;
            tree.complete();
            if !status.success() {
                return Err(invalid("Git could not read this checkout."));
            }
        }
        Ok(bytes)
    })
    .await
    .map_err(|_| invalid("Git review timed out."))?
}

pub(super) async fn records(root: &File, args: &[&str]) -> Result<String, ProtoError> {
    let bytes = git(root, args, LIST_LIMIT).await?;
    if bytes.len() > LIST_LIMIT {
        return Err(invalid("Too many changes to review."));
    }
    String::from_utf8(bytes).map_err(|_| malformed())
}

pub(crate) struct Checkout {
    pub(crate) path: PathBuf,
    pub(crate) directory: File,
}

impl Checkout {
    fn open_file(&self, path: &str) -> Result<File, ProtoError> {
        open_relative(
            self.directory.try_clone().map_err(io)?,
            Path::new(path),
            false,
        )
    }
}

pub(crate) async fn checkout(workspace: &Path, cwd: Option<&Path>) -> Result<Checkout, ProtoError> {
    let cwd = cwd.ok_or_else(denied)?;
    let terminal = open_workspace_path(
        workspace,
        cwd.strip_prefix(workspace).map_err(|_| denied())?,
        true,
    )?;
    let path = records(&terminal, &["rev-parse", "--show-toplevel"]).await?;
    let root = Path::new(path.strip_suffix('\n').ok_or_else(malformed)?);
    let relative = root.strip_prefix(workspace).map_err(|_| denied())?;
    if !cwd.starts_with(root) {
        return Err(denied());
    }
    let directory = if cwd == root {
        terminal
    } else {
        open_workspace_path(workspace, relative, true)?
    };
    Ok(Checkout {
        directory,
        path: root.to_owned(),
    })
}

// A rename in --numstat -z has an empty name field followed by two
// NUL-terminated paths. Keys are always the destination, as in status.
fn counts(raw: &str) -> Result<HashMap<&str, LineCounts>, ProtoError> {
    let mut map = HashMap::new();
    let mut rows = raw.split_terminator('\0');
    while let Some(row) = rows.next() {
        let mut fields = row.splitn(3, '\t');
        let added = fields.next().ok_or_else(malformed)?;
        let deleted = fields.next().ok_or_else(malformed)?;
        let mut path = fields.next().ok_or_else(malformed)?;
        if path.is_empty() {
            rows.next().ok_or_else(malformed)?;
            path = rows.next().ok_or_else(malformed)?;
        }
        if added != "-" && deleted != "-" {
            map.insert(
                path,
                LineCounts {
                    added: added.parse().map_err(|_| malformed())?,
                    deleted: deleted.parse().map_err(|_| malformed())?,
                },
            );
        }
    }
    Ok(map)
}

fn parse_status(status: &str, staged: &str, unstaged: &str) -> Result<ChangeSet, ProtoError> {
    let staged = counts(staged)?;
    let unstaged = counts(unstaged)?;
    let mut set = ChangeSet {
        relative: String::new(),
        head: None,
        branch: None,
        revision: String::new(),
        entries: vec![],
    };
    let mut records = status.split_terminator('\0');
    while let Some(record) = records.next() {
        if let Some(head) = record.strip_prefix("# branch.oid ") {
            set.head = (head != "(initial)").then(|| head.into());
            continue;
        }
        if let Some(branch) = record.strip_prefix("# branch.head ") {
            set.branch = (branch != "(detached)").then(|| branch.into());
            continue;
        }
        // Porcelain v2 has a fixed number of fields before the raw path.
        let (kind, rest) = record.split_once(' ').ok_or_else(malformed)?;
        let (xy, path) = match kind {
            "#" => continue,
            "?" => ("??", rest),
            "1" | "2" | "u" => {
                let fields = match kind {
                    "1" => 8,
                    "2" => 9,
                    _ => 10,
                };
                let mut parts = rest.splitn(fields, ' ');
                (
                    parts.next().ok_or_else(malformed)?,
                    parts.last().ok_or_else(malformed)?,
                )
            }
            _ => return Err(malformed()),
        };
        let old_path = if kind == "2" {
            Some(records.next().ok_or_else(malformed)?.into())
        } else {
            None
        };
        if set.entries.len() >= ENTRY_LIMIT {
            return Err(invalid("Too many changed paths to review."));
        }
        if xy.len() != 2 || !xy.is_ascii() || path.is_empty() {
            return Err(malformed());
        }
        let conflicted = kind == "u";
        set.entries.push(ChangedPath {
            conflicted,
            path: path.into(),
            old_path,
            index: xy[..1].replace('.', " "),
            worktree: xy[1..].replace('.', " "),
            staged: if conflicted {
                None
            } else {
                staged.get(path).copied()
            },
            unstaged: if conflicted {
                None
            } else {
                unstaged.get(path).copied()
            },
        });
    }
    Ok(set)
}

// Porcelain v2 includes HEAD and index blob IDs but omits working file
// contents. Include them too, even when an edit preserves the line counts.
pub(super) type Manifest = HashMap<String, Option<(bool, [u8; 32])>>;

fn revision(
    root: &Checkout,
    status: &str,
    entries: &[ChangedPath],
) -> Result<(String, Manifest), ProtoError> {
    use std::os::unix::fs::MetadataExt;
    let mut files = Manifest::new();
    use std::io::Read;
    let mut hash = Sha256::new();
    hash.update(root.path.as_os_str().as_encoded_bytes());
    hash.update([0]);
    let meta = root.directory.metadata().map_err(io)?;
    hash.update(meta.dev().to_be_bytes());
    hash.update(meta.ino().to_be_bytes());
    hash.update(status.as_bytes());
    let mut budget = 128 * 1024 * 1024_u64;
    let mut buf = [0; 32 * 1024];
    for entry in entries {
        if entry.worktree == "D" {
            files.insert(entry.path.clone(), None);
        }
        if matches!(entry.worktree.as_str(), " " | "D") {
            continue;
        }
        let Ok(file) = root.open_file(&entry.path) else {
            // Symlinks and special files cannot be opened for review.
            hash.update([0]);
            continue;
        };
        let executable = file.metadata().map_err(io)?.mode() & 0o100 != 0;
        hash.update([1, u8::from(executable)]);
        let mut contents = Sha256::new();
        let mut reader = file.take(budget + 1);
        loop {
            let n = reader.read(&mut buf).map_err(io)?;
            if n == 0 {
                break;
            }
            budget = budget
                .checked_sub(n as u64)
                .ok_or_else(|| invalid("Changed working files exceed the 128 MiB review limit."))?;
            contents.update(&buf[..n]);
        }
        let digest: [u8; 32] = contents.finalize().into();
        hash.update(digest);
        files.insert(entry.path.clone(), Some((executable, digest)));
    }
    use std::fmt::Write;
    let mut revision = String::with_capacity(64);
    for byte in hash.finalize() {
        write!(revision, "{byte:02x}").unwrap();
    }
    Ok((revision, files))
}

async fn changes(root: &Checkout) -> Result<ChangeSet, ProtoError> {
    snapshot(root).await.map(|(set, _)| set)
}

pub(super) async fn snapshot(root: &Checkout) -> Result<(ChangeSet, Manifest), ProtoError> {
    let status = records(
        &root.directory,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "--no-ahead-behind",
            "--untracked-files=all",
            "--find-renames",
            "-z",
        ],
    )
    .await?;
    let mut args = DIFF.to_vec();
    args.extend(["--numstat", "-z"]);
    let unstaged = records(&root.directory, &args).await?;
    args.push("--cached");
    let staged = records(&root.directory, &args).await?;
    let root = Checkout {
        directory: root.directory.try_clone().map_err(io)?,
        path: root.path.clone(),
    };
    tokio::task::spawn_blocking(move || {
        let mut set = parse_status(&status, &staged, &unstaged)?;
        let (digest, files) = revision(&root, &status, &set.entries)?;
        set.revision = digest;
        Ok((set, files))
    })
    .await
    .map_err(|e| ProtoError::Internal(e.to_string()))?
}

pub(crate) async fn list(workspace: &Path, cwd: Option<&Path>) -> Result<ChangeSet, ProtoError> {
    let root = checkout(workspace, cwd).await?;
    list_checkout(workspace, &root).await
}

pub(crate) async fn list_checkout(
    workspace: &Path,
    root: &Checkout,
) -> Result<ChangeSet, ProtoError> {
    let mut set = changes(root).await?;
    set.relative = root
        .path
        .strip_prefix(workspace)
        .map_err(|_| denied())?
        .to_str()
        .ok_or_else(malformed)?
        .into();
    Ok(set)
}

pub(crate) async fn diff(
    workspace: &Path,
    cwd: Option<&Path>,
    revision: &str,
    path: &str,
    section: DiffSection,
) -> Result<FilePreview, ProtoError> {
    let root = checkout(workspace, cwd).await?;
    let set = changes(&root).await?;
    if set.revision != revision {
        return Err(invalid(
            "The checkout changed. Refresh Changes and select the file again.",
        ));
    }
    let entry = set
        .entries
        .iter()
        .find(|e| {
            e.path == path
                && match section {
                    DiffSection::Staged => !matches!(e.index.as_str(), " " | "?"),
                    DiffSection::Unstaged => !matches!(e.worktree.as_str(), " " | "?"),
                    DiffSection::Untracked => e.index == "?",
                }
        })
        .ok_or_else(denied)?;
    preview(&root, entry, section).await
}

pub(crate) async fn preview(
    root: &Checkout,
    entry: &ChangedPath,
    section: DiffSection,
) -> Result<FilePreview, ProtoError> {
    let path = entry.path.as_str();
    if entry.conflicted {
        return Err(invalid(
            "Resolve the Git conflict before previewing this path.",
        ));
    }
    // Staged content and deletions refer to objects covered by the index
    // and HEAD IDs. Working content must be a regular file we can hash.
    if section != DiffSection::Staged && entry.worktree != "D" {
        let file = root.open_file(path)?;
        if section == DiffSection::Untracked {
            return tokio::task::spawn_blocking(move || super::preview_file(file))
                .await
                .map_err(|e| ProtoError::Internal(e.to_string()))?;
        }
    }
    let mut args = DIFF.to_vec();
    let staged = section == DiffSection::Staged;
    if staged {
        args.push("--cached");
    }
    args.extend(["--", path]);
    let status = if staged {
        &entry.index
    } else {
        &entry.worktree
    };
    if matches!(status.as_str(), "R" | "C")
        && let Some(old) = entry.old_path.as_deref()
    {
        args.push(old);
    }
    let bytes = git(&root.directory, &args, TEXT_LIMIT).await?;
    let size = bytes.len() as u64;
    Ok(super::text_preview(bytes, size))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};

    fn git(root: &Path, args: &[&str]) {
        let out = Command::new("git")
            .current_dir(root)
            .args([
                "-c",
                "user.name=Review",
                "-c",
                "user.email=review@example.org",
                "-c",
                "commit.gpgSign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[tokio::test]
    async fn phase_02_diff_renamed_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-b", "main"]);
        fs::write(root.join("old name"), "keep this whole line\nold\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-m", "base"]);
        git(root, &["mv", "old name", "new\tname"]);
        fs::write(root.join("new\tname"), "keep this whole line\nnew\nmore\n").unwrap();
        git(root, &["add", "."]);
        let root = root.canonicalize().unwrap();
        let set = list(&root, Some(&root)).await.unwrap();
        assert_eq!(set.entries.len(), 1);
        let entry = &set.entries[0];
        assert_eq!(entry.old_path.as_deref(), Some("old name"));
        assert_eq!(entry.path, "new\tname");
        assert_eq!(entry.index, "R");
        assert_eq!(
            entry.staged,
            Some(LineCounts {
                added: 2,
                deleted: 1
            })
        );
    }

    #[tokio::test]
    async fn phase_02_diff_unborn_head() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-b", "initial"]);
        fs::write(root.join("first"), "a\nb\n").unwrap();
        git(root, &["add", "."]);
        fs::write(root.join("other file"), "first draft").unwrap();
        let root = root.canonicalize().unwrap();
        let set = list(&root, Some(&root)).await.unwrap();
        assert_eq!(set.head, None);
        assert_eq!(set.branch.as_deref(), Some("initial"));
        assert_eq!(set.entries.len(), 2);
        assert_eq!(set.entries[0].index, "A");
        assert_eq!(
            set.entries[0].staged,
            Some(LineCounts {
                added: 2,
                deleted: 0
            })
        );
        assert_eq!(set.entries[1].path, "other file");
        assert_eq!(set.entries[1].worktree, "?");
    }
    #[tokio::test]
    async fn phase_02_literal_paths_sections_and_stale_edits() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = ":(glob)*";
        git(&root, &["init", "-b", "main"]);
        fs::write(root.join(path), "staged\n").unwrap();
        fs::write(root.join("another"), "unrelated\n").unwrap();
        git(&root, &["add", "."]);
        fs::write(root.join(path), "working\n").unwrap();
        git(&root, &["config", "diff.external", "false"]);
        let set = list(&root, Some(&root)).await.unwrap();
        let read = |section| diff(&root, Some(&root), &set.revision, path, section);
        let patch = read(DiffSection::Staged).await.unwrap().text.unwrap();
        assert!(patch.contains("+staged"));
        assert!(!patch.contains("working") && !patch.contains("unrelated"));
        assert!(
            read(DiffSection::Unstaged)
                .await
                .unwrap()
                .text
                .unwrap()
                .contains("+working")
        );
        assert!(read(DiffSection::Untracked).await.is_err());
        fs::write(root.join(path), "changed\n").unwrap();
        assert!(read(DiffSection::Unstaged).await.is_err());
    }

    #[tokio::test]
    async fn phase_02_checkout_is_scoped_to_the_pane() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let main = root.join("main");
        let other = root.join("other");
        fs::create_dir(&main).unwrap();
        git(&main, &["init", "-b", "main"]);
        git(&main, &["commit", "--allow-empty", "-m", "base"]);
        git(&main, &["worktree", "add", "-b", "branch", "../other"]);
        let nested = other.join("subdir");
        fs::create_dir(&nested).unwrap();
        fs::write(main.join("draft"), "main").unwrap();
        fs::write(other.join("draft"), "second").unwrap();
        let a = list(&root, Some(&main)).await.unwrap();
        let b = list(&root, Some(&nested)).await.unwrap();
        assert_eq!(a.branch.as_deref(), Some("main"));
        assert_eq!(b.branch.as_deref(), Some("branch"));
        assert_eq!(b.relative, "other");
        let read = |revision| {
            diff(
                &root,
                Some(&nested),
                revision,
                "draft",
                DiffSection::Untracked,
            )
        };
        assert!(read(&a.revision).await.is_err());
        assert_eq!(
            read(&b.revision).await.unwrap().text.as_deref(),
            Some("second")
        );
        assert!(list(&nested, Some(&nested)).await.is_err());
        assert!(list(&main, Some(&other)).await.is_err());
        assert!(list(&main, None).await.is_err());
        assert!(
            diff(
                &root,
                Some(&nested),
                &b.revision,
                "../main/draft",
                DiffSection::Untracked
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn phase_02_truncates_patches_and_denies_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        git(&root, &["init"]);
        fs::write(root.join("large"), "x".repeat(TEXT_LIMIT + 3000)).unwrap();
        git(&root, &["add", "."]);
        std::os::unix::fs::symlink("/etc/passwd", root.join("link")).unwrap();
        let set = list(&root, Some(&root)).await.unwrap();
        let patch = diff(
            &root,
            Some(&root),
            &set.revision,
            "large",
            DiffSection::Staged,
        )
        .await
        .unwrap();
        assert!(patch.truncated);
        assert_eq!(patch.text.unwrap().len(), TEXT_LIMIT);
        assert!(
            diff(
                &root,
                Some(&root),
                &set.revision,
                "link",
                DiffSection::Untracked
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn phase_02_validated_checkout_survives_ancestor_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let workspace = base.join("workspace");
        let repo = workspace.join("repo");
        let outside = base.join("outside");
        for (root, branch) in [(&repo, "selected"), (&outside.join("repo"), "other")] {
            fs::create_dir_all(root).unwrap();
            git(root, &["init", "-b", branch]);
            fs::write(root.join(branch), branch).unwrap();
        }
        let pinned = checkout(&workspace, Some(&repo)).await.unwrap();
        fs::rename(&workspace, base.join("moved")).unwrap();
        std::os::unix::fs::symlink(&outside, &workspace).unwrap();
        let set = changes(&pinned).await.unwrap();
        assert_eq!(set.branch.as_deref(), Some("selected"));
        assert_eq!(set.entries[0].path, "selected");
    }

    #[tokio::test]
    async fn phase_02_declines_unhashed_symlinks_and_submodules() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let link = root.join("link");
        let sub = root.join("module");
        fs::create_dir(&sub).unwrap();
        for path in [&root, &sub] {
            git(path, &["init", "-b", "main"]);
        }
        git(&sub, &["commit", "--allow-empty", "-m", "first"]);
        symlink("first", &link).unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-m", "base"]);
        fs::remove_file(&link).unwrap();
        symlink("second", &link).unwrap();
        git(&sub, &["commit", "--allow-empty", "-m", "next"]);
        let set = list(&root, Some(&root)).await.unwrap();
        assert_eq!(set.entries.len(), 2);
        for path in ["link", "module"] {
            assert!(
                diff(
                    &root,
                    Some(&root),
                    &set.revision,
                    path,
                    DiffSection::Unstaged
                )
                .await
                .is_err(),
                "{path}"
            );
        }
    }

    #[tokio::test]
    async fn phase_02_declines_unresolved_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        git(&root, &["init", "-b", "main"]);
        for name in ["base", "one", "two"] {
            if name == "one" {
                git(&root, &["checkout", "-b", "side"]);
            }
            if name == "two" {
                git(&root, &["checkout", "main"]);
            }
            fs::write(root.join("note"), name).unwrap();
            git(&root, &["add", "."]);
            git(&root, &["commit", "-m", name]);
        }
        assert!(
            !Command::new("git")
                .current_dir(&root)
                .args([
                    "-c",
                    "user.name=Review",
                    "-c",
                    "user.email=review@example.org",
                    "merge",
                    "side"
                ])
                .output()
                .unwrap()
                .status
                .success()
        );
        let set = list(&root, Some(&root)).await.unwrap();
        let entry = &set.entries[0];
        assert!(entry.conflicted);
        assert!(entry.staged.is_none() && entry.unstaged.is_none());
        for section in [DiffSection::Staged, DiffSection::Unstaged] {
            assert!(
                diff(&root, Some(&root), &set.revision, "note", section)
                    .await
                    .is_err()
            );
        }
    }
}
