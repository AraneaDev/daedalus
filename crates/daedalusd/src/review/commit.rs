//! Prepare a commit without ever lending Git the user's writable index.
//! Only the final compare-and-swap updates a branch. Hooks and signing can
//! take time, so repeat the review and resolve the live pane after them.
use super::{
    changes::{self, Checkout, Manifest},
    io,
};
use crate::process::tree::ProcessTree;
use daedalus_proto::ProtoError;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::AsyncReadExt;

fn invalid(reason: &str) -> ProtoError {
    ProtoError::InvalidRequest(reason.into())
}
fn stale() -> ProtoError {
    invalid("The checkout changed. Refresh Changes and review it again.")
}
fn unsupported() -> ProtoError {
    invalid(
        "Commit all requires a full checkout with regular files and no conflicts or Git operation in progress. Use Git for this checkout.",
    )
}

struct Proposal<'a> {
    root: &'a Checkout,
    index: PathBuf,
    git_dir: PathBuf,
}

impl Proposal<'_> {
    fn command(&self) -> Result<tokio::process::Command, ProtoError> {
        let mut command = changes::command(&self.root.directory)?;
        command
            .env("GIT_INDEX_FILE", &self.index)
            .env("GIT_DIR", &self.git_dir)
            .env("GIT_WORK_TREE", ".")
            .env("GIT_EDITOR", ":");
        Ok(command)
    }

    // Keep the compare-and-swap open until Git's prepared hook returns.
    // The branch is locked at this point, but is still safe to abort.
    async fn publish_confirmed(
        &self,
        reference: &str,
        id: &str,
        old: &str,
        verify: impl Future<Output = Result<(), ProtoError>>,
    ) -> Result<(), ProtoError> {
        use tokio::io::AsyncWriteExt;
        let mut command = self.command()?;
        command
            .args(["update-ref", "-m", "commit: Daedalus", "--stdin"])
            .stdin(Stdio::piped());
        let (mut child, tree) = ProcessTree::spawn(&mut command).await.map_err(io)?;
        let mut input = child.stdin.take().ok_or_else(unsupported)?;
        let mut output = child.stdout.take().ok_or_else(unsupported)?;
        let failed = || {
            invalid("Git could not publish the reviewed branch. Check Git status and review again.")
        };
        tokio::time::timeout(Duration::from_secs(30), async {
            let prepare = format!("start\nupdate {reference} {id} {old}\nprepare\n");
            input.write_all(prepare.as_bytes()).await.map_err(io)?;
            let expected = b"start: ok\nprepare: ok\n";
            let mut response = [0; b"start: ok\nprepare: ok\n".len()];
            output
                .read_exact(&mut response)
                .await
                .map_err(|_| failed())?;
            if &response != expected {
                return Err(failed());
            }
            let result = verify.await;
            let decision = if result.is_ok() {
                "commit\n"
            } else {
                "abort\n"
            };
            input.write_all(decision.as_bytes()).await.map_err(io)?;
            drop(input);
            let status = child.wait().await.map_err(io)?;
            tree.complete();
            result?;
            if !status.success() {
                return Err(failed());
            }
            Ok(())
        })
        .await
        .map_err(|_| invalid("Git reference transaction timed out. Check Git status and lock files before retrying."))?
    }

    async fn run(&self, args: &[&str], limit: usize) -> Result<Vec<u8>, ProtoError> {
        let mut command = self.command()?;
        command.args(args).stderr(Stdio::piped());
        let (mut child, tree) = ProcessTree::spawn(&mut command).await.map_err(io)?;
        let mut stdout = child.stdout.take().unwrap().take(limit as u64 + 1);
        let mut stderr = child.stderr.take().unwrap().take(16385);
        let mut out = vec![];
        let mut err = vec![];
        tokio::time::timeout(Duration::from_secs(30), async {
            tokio::try_join!(stdout.read_to_end(&mut out), stderr.read_to_end(&mut err))
                .map_err(io)?;
            if out.len() > limit || err.len() > 16384 {
                return Err(invalid(
                    "Git output exceeded the commit limit. Check Git status.",
                ));
            }
            let status = child.wait().await.map_err(io)?;
            tree.complete();
            if !status.success() {
                return Err(invalid(&format!(
                    "Git {} failed. {}",
                    args[0],
                    String::from_utf8_lossy(&err).trim()
                )));
            }
            Ok(out)
        })
        .await
        .map_err(|_| invalid("Git timed out. Check Git status before trying again."))?
    }
    async fn git(&self, args: &[&str]) -> Result<String, ProtoError> {
        String::from_utf8(self.run(args, 1024 * 1024).await?)
            .map(|s| s.trim_end_matches('\n').to_owned())
            .map_err(|_| unsupported())
    }

    // The original index is already covered by porcelain's staged object
    // IDs. Validate every delta from it, including mode and raw blob bytes.
    async fn validate(
        &self,
        base: &str,
        tree: &str,
        mut files: Manifest,
    ) -> Result<(), ProtoError> {
        let raw = self
            .git(&[
                "diff-tree",
                "--no-commit-id",
                "-r",
                "--raw",
                "--no-abbrev",
                "--no-renames",
                "-z",
                base,
                tree,
            ])
            .await?;
        let mut fields = raw.split_terminator('\0');
        while let Some(header) = fields.next() {
            let path = fields.next().ok_or_else(unsupported)?;
            let mut columns = header.split(' ');
            let mode = columns.nth(1).ok_or_else(unsupported)?;
            let oid = columns.nth(1).ok_or_else(unsupported)?;
            match files.remove(path).ok_or_else(stale)? {
                None if mode == "000000" => (),
                Some((executable, digest))
                    if mode == if executable { "100755" } else { "100644" } =>
                {
                    let bytes = self
                        .run(&["cat-file", "blob", oid], 128 * 1024 * 1024)
                        .await?;
                    if <[u8; 32]>::from(Sha256::digest(&bytes)) != digest {
                        return Err(invalid(
                            "Staged content differs from review. Check Git filters and refresh Changes.",
                        ));
                    }
                }
                _ => return Err(stale()),
            }
        }
        if !files.is_empty() {
            return Err(stale());
        }
        Ok(())
    }
}

fn check_operation(dir: &Path) -> Result<(), ProtoError> {
    for name in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
        "BISECT_LOG",
    ] {
        if dir.join(name).try_exists().map_err(io)? {
            return Err(unsupported());
        }
    }
    Ok(())
}

fn read_index(path: &Path) -> Result<Option<Vec<u8>>, ProtoError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && meta.len() <= 128 * 1024 * 1024 => {
            fs::read(path).map(Some).map_err(io)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => Err(unsupported()),
    }
}

fn check_confirmed_message(path: &Path, expected: &str) -> Result<(), ProtoError> {
    use std::{io::Read, os::unix::fs::OpenOptionsExt};
    let changed = || invalid("A hook changed the commit message. Review again.");
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK | nix::libc::O_NOCTTY)
        .open(path)
        .map_err(|_| changed())?;
    if !file.metadata().map_err(io)?.is_file() {
        return Err(changed());
    }
    let mut bytes = Vec::new();
    file.take(expected.len() as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes != expected.as_bytes() {
        return Err(changed());
    }
    Ok(())
}

pub(crate) fn validate_message(message: &str) -> Result<(), ProtoError> {
    if message.trim().is_empty() || message.len() > 4096 || message.contains('\0') {
        return Err(invalid(
            "Enter a nonblank commit message of at most 4096 bytes.",
        ));
    }
    Ok(())
}

pub(crate) enum Message<'a> {
    Local(&'a str),
    Confirmed(&'a str),
}

impl<'a> From<&'a str> for Message<'a> {
    fn from(value: &'a str) -> Self {
        Self::Local(value)
    }
}

pub(crate) async fn commit_all<'a>(
    workspace: &Path,
    cwd: Option<&Path>,
    revision: &str,
    message: impl Into<Message<'a>>,
    check: impl Future<Output = Result<(), ProtoError>>,
) -> Result<String, ProtoError> {
    let message = message.into();
    let confirmed = matches!(message, Message::Confirmed(_));
    let (Message::Confirmed(message) | Message::Local(message)) = message;
    validate_message(message)?;
    let root = changes::checkout(workspace, cwd).await?;
    let git_dir = changes::records(&root.directory, &["rev-parse", "--absolute-git-dir"]).await?;
    let git_dir = PathBuf::from(git_dir.strip_suffix('\n').ok_or_else(unsupported)?);
    if !git_dir.is_absolute()
        || root
            .path
            .join(".git")
            .symlink_metadata()
            .map_err(io)?
            .is_symlink()
    {
        return Err(unsupported());
    }
    // A linked worktree points back at its own .git file. An arbitrary
    // gitfile must never redirect a commit to a different repository.
    let marker = root.path.join(".git");
    if git_dir != marker {
        let back = fs::read_to_string(git_dir.join("gitdir")).map_err(|_| unsupported())?;
        if Path::new(back.strip_suffix('\n').unwrap_or(&back)) != marker {
            return Err(unsupported());
        }
    }
    check_operation(&git_dir)?;
    let index = git_dir.join("index");
    // Reserve Git's normal index lock before snapshotting. Dropping this
    // guard on any failure leaves the real index byte-for-byte unchanged.
    let lock_path = git_dir.join("index.lock");
    fs::File::create_new(&lock_path)
        .map_err(|_| invalid("Git index is busy or read-only. Check Git status."))?;
    let lock = tempfile::TempPath::try_from_path(lock_path).map_err(io)?;
    let original = read_index(&index)?;
    let (review, files) = changes::snapshot(&root).await?;
    if review.revision != revision {
        return Err(stale());
    }
    let branch = review
        .branch
        .as_deref()
        .ok_or_else(|| invalid("Switch to a branch before committing."))?;
    let reference = format!("refs/heads/{branch}");
    if review.entries.is_empty()
        || review.entries.iter().any(|e| {
            e.conflicted
                || (!matches!(e.worktree.as_str(), " " | "D" | "M" | "A" | "?")
                    || e.worktree != " " && !files.contains_key(&e.path))
        })
    {
        return Err(unsupported());
    }
    let temp = tempfile::tempdir_in(&git_dir).map_err(io)?;
    let p = Proposal {
        root: &root,
        index: temp.path().join("index"),
        git_dir: git_dir.clone(),
    };
    if let Some(bytes) = &original {
        fs::write(&p.index, bytes).map_err(io)?;
    }
    if p.git(&["config", "--bool", "--default=false", "core.sparseCheckout"])
        .await?
        == "true"
    {
        return Err(unsupported());
    }
    let base = p.git(&["write-tree"]).await?;
    p.git(&["add", "-A", "--", "."]).await?;
    let tree = p.git(&["write-tree"]).await?;
    p.validate(&base, &tree, files).await?;
    let changed = p
        .git(&[
            "diff",
            "--cached",
            "--name-only",
            "--no-renames",
            "--no-ext-diff",
            "--ignore-submodules=none",
            "-z",
        ])
        .await?;
    if changed.is_empty() {
        return Err(invalid("No changes to commit."));
    }
    let included: std::collections::HashSet<_> = review
        .entries
        .iter()
        .flat_map(|entry| std::iter::once(entry.path.as_str()).chain(entry.old_path.as_deref()))
        .collect();
    if changed
        .split_terminator('\0')
        .any(|path| !included.contains(path))
    {
        return Err(stale());
    }
    let msg = temp.path().join("COMMIT_EDITMSG");
    let mut expected = if confirmed { message } else { message.trim() }.to_owned();
    if !expected.ends_with('\n') {
        expected.push('\n');
    }
    fs::write(&msg, &expected).map_err(io)?;
    let msg = msg.to_str().ok_or_else(unsupported)?;
    p.git(&["hook", "run", "--ignore-missing", "pre-commit"])
        .await?;
    p.git(&[
        "hook",
        "run",
        "--ignore-missing",
        "prepare-commit-msg",
        "--",
        msg,
        "message",
    ])
    .await?;
    p.git(&["hook", "run", "--ignore-missing", "commit-msg", "--", msg])
        .await?;
    if confirmed {
        check_confirmed_message(Path::new(msg), &expected)?;
    } else if fs::read_to_string(msg).map_err(io)?.trim().is_empty() {
        return Err(invalid("The commit hook cleared the message."));
    }
    let mut args = vec!["commit-tree", &tree, "-F", msg];
    if let Some(head) = review.head.as_deref() {
        args.extend(["-p", head]);
    }
    if p.git(&["config", "--bool", "--default=false", "commit.gpgSign"])
        .await?
        == "true"
    {
        args.push("-S");
    }
    let id = p.git(&args).await?;
    if confirmed {
        let object = p.run(&["cat-file", "commit", &id], 1024 * 1024).await?;
        if object
            .windows(2)
            .position(|w| w == b"\n\n")
            .is_none_or(|i| &object[i + 2..] != expected.as_bytes())
        {
            return Err(invalid("The signed message changed. Review again."));
        }
    }
    if p.git(&["write-tree"]).await? != tree {
        return Err(invalid("A hook changed the proposed tree. Review again."));
    }
    fs::copy(&p.index, &lock).map_err(io)?;
    let verify = async {
        if changes::list(workspace, cwd).await?.revision != revision
            || read_index(&index)? != original
            || p.git(&["symbolic-ref", "HEAD"]).await? != reference
            || changes::records(&root.directory, &["rev-parse", "--absolute-git-dir"])
                .await?
                .strip_suffix('\n')
                != git_dir.to_str()
        {
            return Err(stale());
        }
        check_operation(&git_dir)?;
        check.await
    };
    let zero = "0".repeat(id.len());
    let old = review.head.as_deref().unwrap_or(&zero);
    let published = if confirmed {
        p.publish_confirmed(&reference, &id, old, verify).await
    } else {
        verify.await?;
        p.git(&["update-ref", "-m", "commit: Daedalus", &reference, &id, old])
            .await
            .map(|_| ())
    };
    // A reference-transaction hook can exceed the output or time limit
    // after Git committed the ref. Check the named branch while holding
    // index.lock. Never retry update-ref or leave a published tree unstaged.
    if let Err(failure) = published
        && p.git(&["rev-parse", "--verify", &reference])
            .await
            .as_deref()
            != Ok(id.as_str())
    {
        return Err(failure);
    }
    lock.persist(&index).map_err(|_| {
        invalid(&format!(
            "Committed {id}, but index refresh failed. Check Git status."
        ))
    })?;
    // Post-commit is advisory, as in git commit. The ref already moved.
    let _ = p
        .git(&["hook", "run", "--ignore-missing", "post-commit"])
        .await;
    Ok(id)
}
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};

    pub(crate) fn git(root: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
    }
    pub(crate) fn repo() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        git(r, &["init", "-b", "main"]);
        for (k, v) in [
            ("user.name", "Review"),
            ("user.email", "review@example.org"),
            ("commit.gpgSign", "false"),
            ("core.hooksPath", ".git/hooks"),
        ] {
            git(r, &["config", k, v]);
        }
        fs::write(r.join("a"), "base").unwrap();
        fs::write(r.join("deleted"), "old").unwrap();
        git(r, &["add", "."]);
        git(r, &["commit", "-m", "base"]);
        fs::remove_file(r.join("deleted")).unwrap();
        fs::write(r.join("a"), "partial").unwrap();
        git(r, &["add", "a"]);
        fs::write(r.join("a"), "complete").unwrap();
        fs::write(r.join("new file"), "draft").unwrap();
        d
    }
    pub(crate) fn state(r: &Path) -> (String, Vec<u8>) {
        (
            git(r, &["rev-parse", "HEAD"]),
            fs::read(r.join(".git/index")).unwrap(),
        )
    }
    async fn review(r: &Path) -> String {
        changes::list(r, Some(r)).await.unwrap().revision
    }

    #[test]
    fn machine_commit_message_rejects_replaced_or_oversized_file() {
        let dir = tempfile::tempdir().unwrap();
        let msg = dir.path().join("msg");
        fs::write(&msg, "ok").unwrap();
        assert!(check_confirmed_message(&msg, "ok").is_ok());
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&msg, &link).unwrap();
        assert!(check_confirmed_message(&link, "ok").is_err());
        fs::write(&msg, "ok!").unwrap();
        assert!(check_confirmed_message(&msg, "ok").is_err());
        assert!(check_confirmed_message(dir.path(), "ok").is_err());
    }

    #[tokio::test]
    async fn phase_03_local_message_hook_still_applies() {
        let d = repo();
        let r = d.path().canonicalize().unwrap();
        let hook = r.join(".git/hooks/commit-msg");
        fs::write(&hook, "#!/bin/sh\necho edited > \"$1\"\n").unwrap();
        fs::set_permissions(hook, fs::Permissions::from_mode(0o755)).unwrap();
        commit_all(&r, Some(&r), &review(&r).await, "original", async {
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(git(&r, &["log", "-1", "--format=%s"]), "edited");
    }

    #[tokio::test]
    async fn phase_03_commit_stale_tree() {
        let d = repo();
        let r = d.path().canonicalize().unwrap();
        let revision = review(&r).await;
        let before = state(&r);
        fs::write(r.join("new file"), "other").unwrap();
        assert!(
            commit_all(&r, Some(&r), &revision, "test", async { Ok(()) })
                .await
                .is_err()
        );
        assert_eq!(before, state(&r));
    }
    #[tokio::test]
    async fn phase_03_commit_hook_failure() {
        let d = repo();
        let r = d.path().canonicalize().unwrap();
        let hook = r.join(".git/hooks/pre-commit");
        fs::write(&hook, "#!/bin/sh\necho rejected >&2\nexit 1\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let before = state(&r);
        let err = commit_all(&r, Some(&r), &review(&r).await, "test", async { Ok(()) })
            .await
            .unwrap_err();
        assert!(err.to_string().contains("rejected"), "{err}");
        assert_eq!(before, state(&r));
    }
    #[tokio::test]
    async fn phase_03_filters_and_hook_edits_must_match_review() {
        let d = repo();
        let r = d.path().canonicalize().unwrap();
        let before = state(&r);
        fs::write(r.join(".git/info/attributes"), "a filter=change\n").unwrap();
        git(&r, &["config", "filter.change.clean", "tr a-z A-Z"]);
        let error = commit_all(&r, Some(&r), &review(&r).await, "test", async { Ok(()) })
            .await
            .unwrap_err();
        assert!(error.to_string().contains("filters"), "{error}");
        assert_eq!(before, state(&r));
        fs::remove_file(r.join(".git/info/attributes")).unwrap();
        let hook = r.join(".git/hooks/commit-msg");
        fs::write(&hook, "#!/bin/sh\necho other > extra\ngit add extra\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let error = commit_all(&r, Some(&r), &review(&r).await, "test", async { Ok(()) })
            .await
            .unwrap_err();
        assert!(error.to_string().contains("hook changed"), "{error}");
        assert_eq!(before, state(&r));
    }

    #[tokio::test]
    async fn phase_03_signing_failure_preserves_staging() {
        let d = repo();
        let r = d.path().canonicalize().unwrap();
        let before = state(&r);
        git(&r, &["config", "commit.gpgSign", "true"]);
        git(&r, &["config", "gpg.format", "openpgp"]);
        git(&r, &["config", "gpg.program", "false"]);
        assert!(
            commit_all(&r, Some(&r), &review(&r).await, "test", async { Ok(()) })
                .await
                .is_err()
        );
        assert_eq!(before, state(&r));
    }

    #[tokio::test]
    async fn phase_03_reconciles_committed_reference_hook_output_overflow() {
        let d = repo();
        let r = d.path().canonicalize().unwrap();
        let hook = r.join(".git/hooks/reference-transaction");
        fs::write(
            &hook,
            r#"#!/bin/sh
if test "$1" = committed; then
    head -c 32768 /dev/zero >&2
fi
"#,
        )
        .unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let before = state(&r);
        let result = commit_all(&r, Some(&r), &review(&r).await, "reviewed", async {
            Ok(())
        })
        .await;
        let head = git(&r, &["rev-parse", "HEAD"]);
        assert_ne!(before.0, head);
        assert_eq!("", git(&r, &["status", "--porcelain"]));
        assert_eq!(result.unwrap(), head);
        assert!(!r.join(".git/index.lock").exists());
    }

    #[tokio::test]
    async fn phase_03_staged_blob_preview_ignores_replacements() {
        use daedalus_proto::actions_v2::DiffSection;
        let d = repo();
        let r = d.path().canonicalize().unwrap();
        git(&r, &["add", "a"]);
        let blob = git(&r, &["rev-parse", ":a"]);
        let replacement = git(&r, &["hash-object", "-w", "new file"]);
        git(&r, &["replace", &blob, &replacement]);
        let revision = review(&r).await;
        let patch = changes::diff(&r, Some(&r), &revision, "a", DiffSection::Staged)
            .await
            .unwrap()
            .text
            .unwrap();
        assert!(
            patch.contains("+complete") && !patch.contains("+draft"),
            "{patch}"
        );
        commit_all(&r, Some(&r), &revision, "reviewed", async { Ok(()) })
            .await
            .unwrap();
        assert_eq!(
            git(&r, &["--no-replace-objects", "show", "HEAD:a"]),
            "complete"
        );
    }

    #[tokio::test]
    async fn phase_03_linked_worktree_commit_keeps_main_unchanged() {
        let d = repo();
        let other = tempfile::tempdir().unwrap();
        let r = d.path().canonicalize().unwrap();
        let other_root = other.path().canonicalize().unwrap().join("linked");
        git(
            &r,
            &[
                "worktree",
                "add",
                "-b",
                "other",
                other_root.to_str().unwrap(),
            ],
        );
        let before = state(&r);
        fs::write(other_root.join("linked only"), "draft").unwrap();
        let id = commit_all(
            &other_root,
            Some(&other_root),
            &review(&other_root).await,
            "linked",
            async { Ok(()) },
        )
        .await
        .unwrap();
        assert_eq!(id, git(&other_root, &["rev-parse", "HEAD"]));
        assert_eq!(before, state(&r));
    }

    #[tokio::test]
    async fn phase_03_commit_includes_deletions() {
        let d = repo();
        let r = d.path().canonicalize().unwrap();
        let revision = review(&r).await;
        let id = commit_all(&r, Some(&r), &revision, "test", async { Ok(()) })
            .await
            .unwrap();
        assert_eq!(id, git(&r, &["rev-parse", "HEAD"]));
        assert_eq!("complete", git(&r, &["show", "HEAD:a"]));
        assert_eq!("draft", git(&r, &["show", "HEAD:new file"]));
        assert_eq!("a\nnew file", git(&r, &["ls-tree", "--name-only", "HEAD"]));
        assert_eq!("", git(&r, &["status", "--porcelain"]));
    }
}
