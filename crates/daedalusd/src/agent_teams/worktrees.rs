//! Git work for team worktrees: creating the `team/<name>` branch and worktree,
//! and reading what a team left in one. These calls block; callers run them in
//! `spawn_blocking`.

use super::store::TeamWorktree;
use crate::worktree::{CreatedWorktree, current_branch, discover_worktrees, run_git_with_timeout};
use daedalus_proto::agent_team::{BRANCH_PREFIX, WorktreeStatus};
use std::ffi::OsStr;
use std::path::Path;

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
) -> Result<(CreatedWorktree, String), String> {
    let base = current_branch(repo).ok_or_else(|| {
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
    Ok((created, base))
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

fn canonical_if_present(path: &Path) -> Result<Option<std::path::PathBuf>, String> {
    match std::fs::canonicalize(path) {
        Ok(path) => Ok(Some(path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Could not resolve {}: {error}", path.display())),
    }
}

fn is_listed(path: &Path) -> Result<bool, String> {
    let Some(canonical) = canonical_if_present(path)? else {
        return Ok(false);
    };
    // A readable match settles the question even if a sibling checkout is inaccessible.
    let mut result = Ok(false);
    for worktree in discover_worktrees(path)? {
        match canonical_if_present(&worktree.path) {
            Ok(Some(listed)) if listed == canonical => return Ok(true),
            Err(error) => result = Err(error),
            Ok(_) => {}
        }
    }
    result
}

/// What a team worktree holds now. `None` when git no longer lists it.
pub(crate) fn status(
    record: &TeamWorktree,
    on_board: bool,
) -> Result<Option<WorktreeStatus>, String> {
    let path = &record.path;
    if !is_listed(path)? {
        return Ok(None);
    }

    let porcelain = git(
        path,
        &["status", "--porcelain", "-z", "--untracked-files=all"],
    )?;
    if !porcelain.status.success() {
        return Err(format!("git status failed: {}", porcelain.stderr.trim()));
    }
    if porcelain.stdout_was_lossy {
        return Err("git status reported a filename that is not valid UTF-8.".to_owned());
    }
    let changes = changed_paths(&porcelain.stdout);

    let range = format!("{}..HEAD", record.base_branch);
    let ahead = git(path, &["rev-list", "--count", &range])?;
    if !ahead.status.success() {
        return Err(format!("git rev-list failed: {}", ahead.stderr.trim()));
    }
    let ahead = ahead
        .stdout
        .trim()
        .parse()
        .map_err(|_| format!("git rev-list gave no commit count: {}", ahead.stdout.trim()))?;

    let ancestor = git(
        path,
        &[
            "merge-base",
            "--is-ancestor",
            &record.branch,
            &record.base_branch,
        ],
    )?;
    let merged = match ancestor.status.code() {
        Some(0) => true,
        Some(1) => false,
        _ => {
            return Err(format!("git merge-base failed: {}", ancestor.stderr.trim()));
        }
    };

    Ok(Some(WorktreeStatus {
        created_at_ms: record.created_at_ms,
        path: record.path.clone(),
        branch: record.branch.clone(),
        base_branch: record.base_branch.clone(),
        agent: record.agent.clone(),
        agent_on_board: on_board,
        uncommitted: u32::try_from(changes.len()).unwrap_or(u32::MAX),
        changes,
        ahead,
        merged,
        error: None,
    }))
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
    let out = git(path, &["symbolic-ref", "--quiet", "HEAD"])?;
    match out.status.code() {
        Some(0) => return Ok(0),
        Some(1) => {}
        _ => return Err(format!("git symbolic-ref failed: {}", out.stderr.trim())),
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

/// `git branch -d`, or `-D` when `force` is set.
pub(crate) fn delete_branch(repo: &Path, branch: &str, force: bool) -> Result<(), String> {
    let flag = if force { "-D" } else { "-d" };
    let out = git(repo, &["branch", flag, "--", branch])?;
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

    fn record(created: &CreatedWorktree, base: &str) -> TeamWorktree {
        TeamWorktree {
            path: created.info.path.clone(),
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
        let (created, base) =
            create_team_worktree(&repo, "builder-1", &temp.path().join("wt")).unwrap();
        assert_eq!(base, "main");
        assert_eq!(created.info.branch.as_deref(), Some("team/builder-1"));
        assert_eq!(
            git(&repo, &["rev-parse", "team/builder-1"]),
            git(&repo, &["rev-parse", "main"])
        );
        assert!(created.info.path.join("a.txt").is_file());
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
        let (created, _) = create_team_worktree(&repo, "builder-1", &base_dir).unwrap();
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
        let (created, _) =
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
    fn status_counts_changes_and_commits_ahead_and_drops_removed_worktrees() {
        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        let (created, base) =
            create_team_worktree(&repo, "builder-1", &temp.path().join("wt")).unwrap();
        let record = record(&created, &base);
        let wt = &record.path;

        let clean = status(&record, true).unwrap().unwrap();
        assert_eq!((clean.uncommitted, clean.ahead, clean.merged), (0, 0, true));
        assert!(clean.agent_on_board);

        std::fs::write(wt.join("a.txt"), "changed\n").unwrap();
        std::fs::write(wt.join("b.txt"), "changed\n").unwrap();
        std::fs::create_dir(wt.join("new")).unwrap();
        std::fs::write(wt.join("new/c.txt"), "c\n").unwrap();
        let dirty = status(&record, false).unwrap().unwrap();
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
        let committed = status(&record, false).unwrap().unwrap();
        assert_eq!(
            (committed.uncommitted, committed.ahead, committed.merged),
            (0, 1, false)
        );

        git(
            &repo,
            &["worktree", "remove", "--force", wt.to_str().unwrap()],
        );
        assert_eq!(status(&record, false).unwrap(), None);
    }

    #[cfg(unix)]
    #[test]
    fn an_unresolvable_path_is_not_a_missing_worktree() {
        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        let (created, base) =
            create_team_worktree(&repo, "builder-1", &temp.path().join("wt")).unwrap();
        let mut record = record(&created, &base);
        record.path = temp.path().join("loop");
        std::os::unix::fs::symlink("loop", &record.path).unwrap();
        assert!(status(&record, false).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_changed_path_must_not_alias_a_confirmed_name_after_decoding() {
        use std::os::unix::ffi::OsStrExt;

        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        let (created, base) =
            create_team_worktree(&repo, "builder-1", &temp.path().join("wt")).unwrap();
        let record = record(&created, &base);
        std::fs::write(record.path.join("valid-\u{fffd}"), "first").unwrap();
        assert_eq!(
            status(&record, false).unwrap().unwrap().changes,
            ["valid-\u{fffd}"]
        );
        std::fs::write(record.path.join(OsStr::from_bytes(b"valid-\xff")), "second").unwrap();
        assert!(status(&record, false).unwrap_err().contains("UTF-8"));
    }

    #[test]
    fn every_changed_path_is_listed_without_a_cap() {
        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        let (created, base) =
            create_team_worktree(&repo, "builder-1", &temp.path().join("wt")).unwrap();
        let record = record(&created, &base);
        for index in 0..30 {
            std::fs::write(record.path.join(format!("f{index}.txt")), "x\n").unwrap();
        }
        let status = status(&record, true).unwrap().unwrap();
        assert_eq!((status.uncommitted, status.changes.len()), (30, 30));
    }

    #[test]
    fn a_branch_is_deleted_safely_unless_forced() {
        let temp = tempfile::tempdir().unwrap();
        let repo = repo(temp.path());
        git(&repo, &["branch", "team/merged"]);
        delete_branch(&repo, "team/merged", false).unwrap();
        git(&repo, &["checkout", "-b", "team/work"]);
        std::fs::write(repo.join("a.txt"), "work\n").unwrap();
        git(&repo, &["commit", "-am", "work"]);
        git(&repo, &["checkout", "main"]);
        assert!(delete_branch(&repo, "team/work", false).is_err());
        delete_branch(&repo, "team/work", true).unwrap();
        assert!(git(&repo, &["branch", "--list", "team/*"]).is_empty());
    }
}
