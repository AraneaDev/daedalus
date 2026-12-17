//! Git work for team worktrees: creating the `team/<name>` branch and worktree,
//! and reading what a team left in one. These calls block; callers run them in
//! `spawn_blocking`.

use super::store::TeamWorktree;
use crate::worktree::{CreatedWorktree, discover_worktrees, run_git_with_timeout};
use daedalus_proto::PaneId;
use daedalus_proto::agent_team::{BRANCH_PREFIX, WorktreeStatus};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use uuid::Uuid;

fn git(dir: &Path, args: &[&str]) -> Result<crate::worktree::GitOutput, String> {
    let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    run_git_with_timeout(dir, &args)
}

/// Creates `team/<name>` and its worktree under `base_dir`. A branch that exists
/// and is not checked out anywhere is reused. Returns the branch it grew from.
pub(crate) fn create_team_worktree(
    repo: &Path,
    name: &str,
    base_dir: &Path,
) -> Result<(CreatedWorktree, String, Uuid), String> {
    let base = attached_branch(repo)?.ok_or_else(|| {
        "The project is on a detached HEAD. Check out a branch before starting a team that works in worktrees."
            .to_string()
    })?;
    let branch = format!("{BRANCH_PREFIX}{name}");
    if let Some(held) = discover_worktrees(repo)?
        .into_iter()
        .find(|worktree| worktree.branch.as_deref() == Some(&branch))
    {
        return Err(format!(
            "Branch {branch} is checked out in {}.",
            held.path.display()
        ));
    }
    let exists = branch_exists(repo, &branch)?;
    let created =
        crate::worktree::create_worktree_for_registration(repo, &branch, !exists, base_dir)?;
    // A successful post-checkout hook can switch or detach HEAD. Leave that checkout intact.
    let path = &created.info.path;
    let actual = attached_branch(path).map_err(|error| {
        format!(
            "{error} Inspect the checkout at {} before retrying.",
            path.display()
        )
    })?;
    if actual.as_deref() != Some(branch.as_str()) {
        return Err(format!(
            "Expected branch {branch}, found {}. Inspect the checkout at {} before retrying.",
            actual.as_deref().unwrap_or("detached HEAD"),
            path.display()
        ));
    }
    let id = Uuid::new_v4();
    if let Err(error) = register(path, id) {
        return match created.rollback() {
            Ok(()) => Err(error),
            Err(reason) => Err(format!("{error}. {reason}")),
        };
    }
    Ok((created, base, id))
}

fn attached_branch(path: &Path) -> Result<Option<String>, String> {
    let out = git(path, &["symbolic-ref", "--quiet", "HEAD"])?;
    match out.status.code() {
        Some(0) if !out.stdout_was_lossy => out
            .stdout
            .trim_end_matches(['\r', '\n'])
            .strip_prefix("refs/heads/")
            .map(|name| Some(name.to_owned()))
            .ok_or_else(|| "HEAD does not point to a local branch.".to_owned()),
        Some(1) => Ok(None),
        _ => Err(format!("git symbolic-ref failed: {}", out.stderr.trim())),
    }
}

// Git removes this private directory when the worktree is unregistered, even if a new
// checkout later reuses the same path, branch and worktree name.
fn registration_file(path: &Path) -> Result<PathBuf, String> {
    let out = git(path, &["rev-parse", "--absolute-git-dir"])?;
    if !out.status.success() || out.stdout_was_lossy {
        return Err(format!(
            "Could not find Git registration for {}.",
            path.display()
        ));
    }
    Ok(Path::new(out.stdout.trim_end()).join("daedalus-team-id"))
}

fn register(path: &Path, id: Uuid) -> Result<(), String> {
    use std::io::Write;
    std::fs::File::create_new(registration_file(path)?)
        .and_then(|mut file| file.write_all(id.as_bytes()))
        .map_err(|error| format!("Could not mark the team worktree: {error}"))
}

fn branch_tip(repo: &Path, branch: &str) -> Result<String, String> {
    let out = git(
        repo,
        &[
            "show-ref",
            "--verify",
            "--hash",
            &format!("refs/heads/{branch}"),
        ],
    )?;
    if !out.status.success() {
        return Err(format!(
            "Could not read branch {branch}: {}",
            out.stderr.trim()
        ));
    }
    Ok(out.stdout.trim().to_owned())
}

/// Whether `refs/heads/<branch>` exists. A lookup git could not do is an error, so a
/// failure never reads as an absent branch.
pub(crate) fn branch_exists(repo: &Path, branch: &str) -> Result<bool, String> {
    let out = git(
        repo,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!("git show-ref failed: {}", out.stderr.trim())),
    }
}

fn canonical_if_present(path: &Path) -> Result<Option<PathBuf>, String> {
    match std::fs::canonicalize(path) {
        Ok(path) => Ok(Some(path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Could not resolve {}: {error}", path.display())),
    }
}

fn is_listed(root: &Path, record: &TeamWorktree) -> Result<bool, String> {
    let path = &record.path;
    let Some(canonical) = canonical_if_present(path)? else {
        return Ok(false);
    };
    let mismatch = || {
        format!(
            "{} no longer matches the registered team worktree on {}.",
            path.display(),
            record.branch
        )
    };
    let worktrees = discover_worktrees(root)?;
    let Some(listed) = worktrees.iter().find(|entry| {
        canonical_if_present(&entry.path).ok().flatten().as_ref() == Some(&canonical)
    }) else {
        return Err(mismatch());
    };
    if listed.is_primary || attached_branch(path)?.is_some_and(|branch| branch != record.branch) {
        return Err(mismatch());
    }
    // A stale registration in the original repository may still name a path
    // that now belongs to another repository.
    if let Some(id) = record.registration_id {
        let marker = registration_file(path)?;
        if std::fs::read(marker).ok().as_deref() != Some(id.as_bytes().as_slice()) {
            return Err(mismatch());
        }
    } else {
        // Older records have no marker. Cross-check both repositories' primary paths.
        let original = worktrees
            .iter()
            .find(|entry| entry.is_primary)
            .ok_or_else(mismatch)?;
        let actual = discover_worktrees(path)?
            .into_iter()
            .find(|entry| entry.is_primary)
            .ok_or_else(mismatch)?;
        if canonical_if_present(&original.path)?.ok_or_else(mismatch)?
            != canonical_if_present(&actual.path)?.ok_or_else(mismatch)?
        {
            return Err(mismatch());
        }
    }
    Ok(true)
}

pub(crate) fn remove_team_worktree(
    root: &Path,
    record: &TeamWorktree,
    force: bool,
) -> Result<(), String> {
    if !is_listed(root, record)? {
        return Err(format!("{} is gone already.", record.path.display()));
    }
    crate::worktree::remove_worktree(&record.path, force).map_err(|error| error.to_string())
}

/// Status and the exact team branch tip checked for ancestry. A missing path returns `None`.
pub(crate) fn status(
    root: &Path,
    record: &TeamWorktree,
    agent_pane: Option<PaneId>,
) -> Result<Option<(WorktreeStatus, String)>, String> {
    let path = &record.path;
    if !is_listed(root, record)? {
        return Ok(None);
    }

    crate::worktree::check_worktree_index(path)?;
    let porcelain = git(
        path,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain",
            "-z",
            "--untracked-files=all",
        ],
    )?;
    crate::worktree::check_worktree_status(&porcelain)?;
    if porcelain.stdout_was_lossy {
        return Err("git status reported a filename that is not valid UTF-8.".to_owned());
    }
    let changes = changed_paths(&porcelain.stdout);

    let base = branch_tip(root, &record.base_branch)?;
    let tip = branch_tip(root, &record.branch)?;
    let range = format!("{base}..HEAD");
    let ahead = git(path, &["rev-list", "--count", &range])?;
    if !ahead.status.success() {
        return Err(format!("git rev-list failed: {}", ahead.stderr.trim()));
    }
    let ahead = ahead
        .stdout
        .trim()
        .parse()
        .map_err(|_| format!("git rev-list gave no commit count: {}", ahead.stdout.trim()))?;

    let ancestor = git(path, &["merge-base", "--is-ancestor", &tip, &base])?;
    let merged = match ancestor.status.code() {
        Some(0) => true,
        Some(1) => false,
        _ => {
            return Err(format!("git merge-base failed: {}", ancestor.stderr.trim()));
        }
    };

    Ok(Some((
        WorktreeStatus {
            registration_id: record.registration_id,
            created_at_ms: record.created_at_ms,
            path: record.path.clone(),
            branch: record.branch.clone(),
            base_branch: record.base_branch.clone(),
            agent: record.agent.clone(),
            agent_on_board: agent_pane.is_some(),
            agent_pane,
            uncommitted: u32::try_from(changes.len()).unwrap_or(u32::MAX),
            changes,
            ahead,
            merged,
            error: None,
        },
        tip,
    )))
}

/// Paths from `git status --porcelain -z`. A rename or copy entry is followed by
/// its source path, which is not a separate change.
fn changed_paths(porcelain: &str) -> Vec<String> {
    let mut fields = porcelain.split('\0').filter(|field| !field.is_empty());
    let mut paths = Vec::new();
    while let Some(entry) = fields.next() {
        let Some(path) = entry.get(3..) else { continue };
        if entry.starts_with(['R', 'C']) || entry[1..].starts_with(['R', 'C']) {
            fields.next();
        }
        paths.push(path.to_string());
    }
    paths
}

/// How many commits the worktree at `path` holds on a detached HEAD that no branch has:
/// the ones removing the worktree would lose. 0 when a branch is checked out.
pub(crate) fn unbranched_commits(path: &Path) -> Result<u32, String> {
    if attached_branch(path)?.is_some() {
        return Ok(0);
    }
    let count = git(
        path,
        &["rev-list", "--count", "HEAD", "--not", "--branches"],
    )?;
    if !count.status.success() {
        return Err(format!("git rev-list failed: {}", count.stderr.trim()));
    }
    count
        .stdout
        .trim()
        .parse()
        .map_err(|_| format!("git rev-list gave no commit count: {}", count.stdout.trim()))
}

/// Check the reviewed tip immediately before asking Git to delete the branch.
/// Only Git knows all the worktrees using it (including detached rebases) and
/// removes its configuration. The comparison and deletion are separate commands.
pub(crate) fn delete_branch(repo: &Path, branch: &str, tip: &str) -> Result<(), String> {
    if branch_tip(repo, branch)? != tip {
        return Err(format!(
            "Could not delete branch {branch}: its tip changed."
        ));
    }
    let out = git(repo, &["branch", "-D", "--", branch])?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "Could not delete branch {branch}: {}",
            out.stderr.trim()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn repo(parent: &Path) -> std::path::PathBuf {
        let repo = parent.join("project");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        std::fs::write(repo.join("b.txt"), "b\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "initial"]);
        repo
    }

    fn record(created: &CreatedWorktree, base: &str, id: Uuid) -> TeamWorktree {
        TeamWorktree {
            path: created.info.path.clone(),
            registration_id: Some(id),
            branch: "team/builder-1".into(),
            base_branch: base.into(),
            agent: "builder-1".into(),
            created_at_ms: 1,
        }
    }

    #[test]
    fn a_new_team_worktree_branches_from_the_current_branch() {
        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        let (created, base, id) =
            create_team_worktree(&repo, "builder-1", &temp.path().join("wt")).unwrap();
        assert_eq!(base, "main");
        assert_eq!(created.info.branch.as_deref(), Some("team/builder-1"));
        assert_eq!(
            git(&repo, &["rev-parse", "team/builder-1"]),
            git(&repo, &["rev-parse", "main"])
        );
        assert!(created.info.path.join("a.txt").is_file());
        let mut legacy = record(&created, &base, id);
        legacy.registration_id = None;
        assert!(is_listed(&repo, &legacy).unwrap());
    }

    #[test]
    fn a_base_branch_keeps_its_trailing_non_breaking_space() {
        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        git(&repo, &["checkout", "-b", "main\u{a0}"]);
        let (created, base, id) =
            create_team_worktree(&repo, "builder-1", &temp.path().join("wt")).unwrap();
        assert_eq!(base, "main\u{a0}");
        assert!(
            status(&repo, &record(&created, &base, id), Some(PaneId::new()))
                .unwrap()
                .is_some()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_hook_that_changes_head_leaves_an_unmarked_checkout_for_inspection() {
        use std::os::unix::fs::PermissionsExt;

        for (args, expected) in [
            ("--detach", None),
            ("-b team/builder-1\u{a0}", Some("team/builder-1\u{a0}")),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let repo = repo(temp.path());
            let hook = repo.join(".git/hooks/post-checkout");
            std::fs::write(
                &hook,
                format!("#!/bin/sh\ngit -c core.hooksPath=/dev/null checkout {args}\n"),
            )
            .unwrap();
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

            let error = match create_team_worktree(&repo, "builder-1", &temp.path().join("wt")) {
                Err(error) => error,
                Ok(_) => panic!("a checkout on the wrong branch must not be registered"),
            };
            let checkout = discover_worktrees(&repo)
                .unwrap()
                .into_iter()
                .find(|entry| !entry.is_primary)
                .unwrap();
            assert!(error.contains(checkout.path.to_str().unwrap()), "{error}");
            assert!(error.contains("team/builder-1"), "{error}");
            assert_eq!(
                attached_branch(&checkout.path).unwrap().as_deref(),
                expected
            );
            assert!(!registration_file(&checkout.path).unwrap().exists());
        }
    }

    #[test]
    fn a_detached_head_is_refused_by_name() {
        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        git(&repo, &["checkout", "--detach"]);
        let error = match create_team_worktree(&repo, "builder-1", &temp.path().join("wt")) {
            Err(error) => error,
            Ok(_) => panic!("a detached HEAD must be refused"),
        };
        assert!(error.contains("detached HEAD"), "{error}");
        assert!(git(&repo, &["branch", "--list", "team/*"]).is_empty());
    }

    #[test]
    fn an_unheld_branch_is_reused_and_a_held_one_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        let base_dir = temp.path().join("wt");
        git(&repo, &["branch", "team/builder-1"]);
        let (created, _, _) = create_team_worktree(&repo, "builder-1", &base_dir).unwrap();
        assert_eq!(created.info.branch.as_deref(), Some("team/builder-1"));

        let error = match create_team_worktree(&repo, "builder-1", &base_dir) {
            Err(error) => error,
            Ok(_) => panic!("a held branch must be refused"),
        };
        assert_eq!(
            error,
            format!(
                "Branch team/builder-1 is checked out in {}.",
                created.info.path.display()
            )
        );
    }

    #[test]
    fn a_branch_git_cannot_look_up_is_an_error_not_absent() {
        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        git(&repo, &["branch", "team/builder-1"]);
        assert_eq!(branch_exists(&repo, "team/builder-1"), Ok(true));
        assert_eq!(branch_exists(&repo, "team/builder-2"), Ok(false));
        // Outside a repository git fails; that must not read as "no such branch".
        let plain = temp.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        let error =
            branch_exists(&plain, "team/builder-1").expect_err("a failed lookup is an error");
        assert!(error.starts_with("git show-ref failed"), "{error}");
    }

    #[test]
    fn only_commits_on_no_branch_count_as_unbranched() {
        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        let (created, _, _) =
            create_team_worktree(&repo, "builder-1", &temp.path().join("wt")).unwrap();
        let wt = &created.info.path;
        git(wt, &["commit", "--allow-empty", "-m", "on the branch"]);
        assert_eq!(unbranched_commits(wt), Ok(0));
        git(wt, &["checkout", "--detach"]);
        assert_eq!(unbranched_commits(wt), Ok(0));
        git(wt, &["commit", "--allow-empty", "-m", "detached 1"]);
        git(wt, &["commit", "--allow-empty", "-m", "detached 2"]);
        assert_eq!(unbranched_commits(wt), Ok(2));
    }

    #[test]
    fn team_review_and_removal_refuse_hidden_index_changes() {
        for flag in ["--assume-unchanged", "--skip-worktree"] {
            let temp = tempfile::tempdir().unwrap();
            let repo = repo(temp.path());
            let (created, base, id) =
                create_team_worktree(&repo, "builder-1", &temp.path().join("wt")).unwrap();
            let record = record(&created, &base, id);
            let path = &record.path;
            git(path, &["update-index", flag, "a.txt"]);
            std::fs::write(path.join("a.txt"), "hidden").unwrap();
            let flags = git(path, &["ls-files", "-v"]);
            assert!(status(&repo, &record, None).unwrap_err().contains("a.txt"));
            std::fs::write(path.join("b.txt"), "visible").unwrap();
            assert!(remove_team_worktree(&repo, &record, true).is_err());
            assert_eq!(git(path, &["ls-files", "-v"]), flags);
            assert_eq!(
                std::fs::read_to_string(path.join("a.txt")).unwrap(),
                "hidden"
            );
        }
    }

    #[test]
    fn status_counts_changes_and_commits_ahead_and_drops_removed_worktrees() {
        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        let (created, base, id) =
            create_team_worktree(&repo, "builder-1", &temp.path().join("wt")).unwrap();
        let record = record(&created, &base, id);
        let wt = &record.path;

        let (clean, _) = status(&repo, &record, Some(PaneId::new()))
            .unwrap()
            .unwrap();
        assert_eq!((clean.uncommitted, clean.ahead, clean.merged), (0, 0, true));
        assert!(clean.agent_on_board);

        std::fs::write(wt.join("a.txt"), "changed\n").unwrap();
        std::fs::write(wt.join("b.txt"), "changed\n").unwrap();
        std::fs::create_dir(wt.join("new")).unwrap();
        std::fs::write(wt.join("new/c.txt"), "c\n").unwrap();
        let (dirty, _) = status(&repo, &record, None).unwrap().unwrap();
        assert_eq!(dirty.uncommitted, 3);
        let mut changes = dirty.changes.clone();
        changes.sort();
        assert_eq!(changes, ["a.txt", "b.txt", "new/c.txt"]);
        assert_eq!(
            (dirty.branch.as_str(), dirty.base_branch.as_str()),
            ("team/builder-1", "main")
        );
        assert!(!dirty.agent_on_board);

        git(wt, &["add", "."]);
        git(wt, &["commit", "-m", "work"]);
        let (committed, _) = status(&repo, &record, None).unwrap().unwrap();
        assert_eq!(
            (committed.uncommitted, committed.ahead, committed.merged),
            (0, 1, false)
        );

        git(
            &repo,
            &["worktree", "remove", "--force", wt.to_str().unwrap()],
        );
        assert_eq!(status(&repo, &record, None).unwrap(), None);
    }

    #[cfg(unix)]
    #[test]
    fn an_unresolvable_path_is_not_a_missing_worktree() {
        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        let (created, base, id) =
            create_team_worktree(&repo, "builder-1", &temp.path().join("wt")).unwrap();
        let mut record = record(&created, &base, id);
        record.path = temp.path().join("loop");
        std::os::unix::fs::symlink("loop", &record.path).unwrap();
        assert!(status(&repo, &record, None).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_changed_path_must_not_alias_a_confirmed_name_after_decoding() {
        use std::os::unix::ffi::OsStrExt;

        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        let (created, base, id) =
            create_team_worktree(&repo, "builder-1", &temp.path().join("wt")).unwrap();
        let record = record(&created, &base, id);
        std::fs::write(record.path.join("valid-\u{fffd}"), "first").unwrap();
        assert_eq!(
            status(&repo, &record, None).unwrap().unwrap().0.changes,
            ["valid-\u{fffd}"]
        );
        std::fs::write(record.path.join(OsStr::from_bytes(b"valid-\xff")), "second").unwrap();
        assert!(status(&repo, &record, None).unwrap_err().contains("UTF-8"));
    }

    #[test]
    fn every_changed_path_is_listed_without_a_cap() {
        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        let (created, base, id) =
            create_team_worktree(&repo, "builder-1", &temp.path().join("wt")).unwrap();
        let record = record(&created, &base, id);
        for index in 0..30 {
            std::fs::write(record.path.join(format!("f{index}.txt")), "x\n").unwrap();
        }
        let (status, _) = status(&repo, &record, Some(PaneId::new()))
            .unwrap()
            .unwrap();
        assert_eq!((status.uncommitted, status.changes.len()), (30, 30));
    }

    #[test]
    fn colliding_tags_do_not_change_the_base_or_hide_unmerged_work() {
        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        git(&repo, &["tag", "main"]);
        let (created, base, id) =
            create_team_worktree(&repo, "builder-1", &temp.path().join("wt")).unwrap();
        assert_eq!(base, "main");
        let record = record(&created, &base, id);
        git(&repo, &["tag", &record.branch]);
        git(&record.path, &["commit", "--allow-empty", "-m", "work"]);
        let (work, tip) = status(&repo, &record, None).unwrap().unwrap();
        assert_eq!((work.ahead, work.merged), (1, false));
        assert_eq!(tip, git(&record.path, &["rev-parse", "HEAD"]));
        git(&repo, &["merge", "--ff-only", &tip]);
        let (merged, _) = status(&repo, &record, None).unwrap().unwrap();
        assert_eq!((merged.ahead, merged.merged), (0, true));
    }

    #[test]
    fn branch_deletion_respects_other_checkouts_and_requires_the_checked_tip() {
        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        let (created, base, id) =
            create_team_worktree(&repo, "builder-1", &temp.path().join("wt")).unwrap();
        let record = record(&created, &base, id);
        let (_, tip) = status(&repo, &record, None).unwrap().unwrap();
        assert!(delete_branch(&repo, &record.branch, &tip).is_err());
        remove_team_worktree(&repo, &record, false).unwrap();
        git(&repo, &["commit", "--allow-empty", "-m", "new work"]);
        git(&repo, &["branch", "-f", &record.branch]);
        assert!(delete_branch(&repo, &record.branch, &tip).is_err());
        let updated = git(&repo, &["rev-parse", "HEAD"]);
        assert_eq!(branch_tip(&repo, &record.branch).unwrap(), updated);
        delete_branch(&repo, &record.branch, &updated).unwrap();
        assert!(!branch_exists(&repo, &record.branch).unwrap());
    }

    #[test]
    fn branch_deletion_respects_a_rebase_and_cleans_up_configuration_afterward() {
        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        let branch = "team/probe";
        let key = "branch.team/probe.description";
        git(&repo, &["checkout", "-b", branch]);
        git(&repo, &["config", key, "keep"]);
        std::fs::write(repo.join("a.txt"), "team\n").unwrap();
        git(&repo, &["commit", "-am", "team"]);
        let tip = branch_tip(&repo, branch).unwrap();
        git(&repo, &["checkout", "main"]);
        std::fs::write(repo.join("a.txt"), "main\n").unwrap();
        git(&repo, &["commit", "-am", "main"]);
        git(&repo, &["checkout", branch]);
        let conflict = super::git(&repo, &["rebase", "main"]).unwrap();
        assert!(!conflict.status.success());
        assert_eq!(attached_branch(&repo), Ok(None));
        assert!(delete_branch(&repo, branch, &tip).is_err());
        assert_eq!(branch_tip(&repo, branch).unwrap(), tip);
        assert_eq!(git(&repo, &["config", "--get", key]), "keep");

        git(&repo, &["rebase", "--abort"]);
        git(&repo, &["checkout", "main"]);
        delete_branch(&repo, branch, &tip).unwrap();
        assert!(!branch_exists(&repo, branch).unwrap());
        let config = super::git(&repo, &["config", "--get", key]).unwrap();
        assert_eq!(config.status.code(), Some(1));
    }

    #[test]
    fn removal_refuses_a_switched_branch_or_a_reused_registration() {
        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        let (created, base, id) =
            create_team_worktree(&repo, "builder-1", &temp.path().join("wt")).unwrap();
        let record = record(&created, &base, id);
        let path = record.path.to_str().unwrap();
        git(&record.path, &["checkout", "-b", "other"]);
        assert!(status(&repo, &record, None).is_err());
        assert!(remove_team_worktree(&repo, &record, true).is_err());
        git(&repo, &["worktree", "remove", path]);
        git(&repo, &["worktree", "add", path, &record.branch]);
        assert!(status(&repo, &record, None).is_err());
        assert!(remove_team_worktree(&repo, &record, true).is_err());
        assert!(record.path.exists());
    }

    #[test]
    fn a_foreign_checkout_cannot_satisfy_a_stale_project_registration() {
        let temp = tempfile::tempdir().unwrap();
        let original = repo(temp.path());
        let other = repo(&temp.path().join("foreign"));
        let (created, base, id) =
            create_team_worktree(&original, "builder-1", &temp.path().join("wt")).unwrap();
        let mut record = record(&created, &base, id);
        std::fs::rename(&record.path, temp.path().join("moved")).unwrap();
        git(
            &other,
            &[
                "worktree",
                "add",
                "-b",
                &record.branch,
                record.path.to_str().unwrap(),
            ],
        );
        assert!(status(&original, &record, None).is_err());
        record.registration_id = None;
        assert!(remove_team_worktree(&original, &record, true).is_err());
        assert!(record.path.exists());
    }
}
