use super::git_command::{
    GIT_PROBE_TIMEOUT, GitOutput, run_git_with_timeout, run_git_with_timeout_for,
};
use daedalus_proto::GitWorkspaceStatus;
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::Path;
use std::time::Instant;

/// Returns the currently checked-out branch name in `dir`, or `None` for detached HEAD or non-git directories.
pub fn current_branch(dir: &Path) -> Option<String> {
    if !dir.is_dir() {
        return None;
    }

    let args = [
        OsStr::new("symbolic-ref"),
        OsStr::new("--short"),
        OsStr::new("HEAD"),
    ];
    let out = run_git_with_timeout(dir, &args).ok()?;
    if !out.status.success() {
        return None;
    }

    let branch = out.stdout.trim();
    if branch.is_empty() {
        None
    } else {
        Some(branch.to_string())
    }
}

fn parse_git_status_v2(output: &str, is_worktree: bool) -> GitObservation {
    let mut changes = 0;
    let mut ahead = 0u32;
    let mut behind = 0u32;
    let mut branch = None;
    let mut upstream = false;

    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("# ") {
            if let Some(head) = rest.strip_prefix("branch.head ") {
                if head != "(detached)" && !head.is_empty() {
                    branch = Some(head.to_string());
                }
            } else if let Some(ab) = rest.strip_prefix("branch.ab ") {
                upstream = true;
                for token in ab.split_whitespace() {
                    if let Some(a) = token.strip_prefix('+') {
                        ahead = a.parse::<u32>().unwrap_or(0);
                    } else if let Some(b) = token.strip_prefix('-') {
                        behind = b.parse::<u32>().unwrap_or(0);
                    }
                }
            }
        } else {
            changes += 1;
        }
    }

    GitObservation {
        status: GitWorkspaceStatus {
            is_worktree,
            dirty: changes != 0,
            ahead,
            behind,
        },
        branch,
        changes,
        upstream,
    }
}

pub(crate) struct GitObservation {
    pub status: GitWorkspaceStatus,
    pub branch: Option<String>,
    pub changes: usize,
    pub upstream: bool,
}

/// Queries Git status without refreshing the index (with a 2s timeout) and returns
/// `(GitWorkspaceStatus, Option<branch_name>)`, or `None` if `path` is not a git repository.
pub fn git_workspace_status_and_branch(
    path: &Path,
) -> Option<(GitWorkspaceStatus, Option<String>)> {
    git_observation(path).map(|observation| (observation.status, observation.branch))
}

pub(crate) fn git_observation(path: &Path) -> Option<GitObservation> {
    try_git_observation(path).ok().flatten()
}

pub(crate) fn probe_git_status_and_branch(
    path: &Path,
) -> Result<(Option<GitWorkspaceStatus>, Option<String>), String> {
    Ok(match try_git_observation(path)? {
        Some(observation) => (Some(observation.status), observation.branch),
        None => (None, None),
    })
}

fn run_git_status(path: &Path) -> Result<GitOutput, String> {
    let args = [
        OsStr::new("--no-optional-locks"),
        OsStr::new("status"),
        OsStr::new("--porcelain=v2"),
        OsStr::new("--branch"),
        OsStr::new("--untracked-files=normal"),
    ];
    run_git_with_timeout_for(path, &args, GIT_PROBE_TIMEOUT)
}

/// Use the status result directly when the caller has already verified the linked checkout.
pub(super) fn git_worktree_is_dirty(path: &Path) -> Result<bool, String> {
    let out = run_git_status(path)?;
    check_worktree_status(&out)?;
    Ok(parse_git_status_v2(&out.stdout, true).status.dirty)
}

// Git may exit successfully with a warning when it cannot read a directory.
pub(crate) fn check_worktree_status(out: &GitOutput) -> Result<(), String> {
    if !out.status.success() || !out.stderr.trim().is_empty() {
        return Err(format!(
            "git status failed ({}): {}",
            out.status,
            out.stderr.trim()
        ));
    }
    Ok(())
}

/// Git status and worktree remove both trust these index flags. Check them
/// before review and again before removal, even when other changes were confirmed.
pub(crate) fn check_worktree_index(path: &Path) -> Result<(), String> {
    let args = ["ls-files", "-v", "-z"].map(OsStr::new);
    let out = run_git_with_timeout(path, &args)?;
    if !out.status.success() || !out.stderr.trim().is_empty() {
        return Err(format!(
            "git ls-files failed ({}): {}",
            out.status,
            out.stderr.trim()
        ));
    }
    for entry in out.stdout.split_terminator('\0') {
        let (tag, name) = entry
            .split_once(' ')
            .ok_or("Malformed git ls-files entry")?;
        let flag = match tag {
            "S" | "s" => {
                if out.stdout_was_lossy {
                    return Err("Cannot verify a skip-worktree path with invalid UTF-8.".into());
                }
                // Sparse checkouts normally omit these files. A dangling
                // symlink still counts as a local file.
                match std::fs::symlink_metadata(path.join(name)) {
                    Err(error) if error.kind() == ErrorKind::NotFound => continue,
                    Err(error) => return Err(format!("Cannot inspect {name:?}: {error}")),
                    Ok(_) => "skip-worktree",
                }
            }
            "h" | "m" | "r" | "c" | "k" | "u" => "assume-unchanged",
            "H" | "M" | "R" | "C" | "K" | "U" => continue,
            _ => return Err(format!("Unknown git ls-files tag {tag:?}")),
        };
        return Err(format!(
            "Cannot verify changes to {name:?} while {flag} is set."
        ));
    }
    Ok(())
}

fn try_git_observation(path: &Path) -> Result<Option<GitObservation>, String> {
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Ok(None),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        Err(error) => return Err(error.to_string()),
    }

    let has_metadata_file = path.join(".git").is_file();
    let start = Instant::now();
    let out = run_git_status(path)?;
    if !out.status.success() {
        let error = out.stderr.trim();
        if error == "fatal: this operation must be run in a work tree"
            || (error.starts_with("fatal: not a git repository ") && !has_repository_marker(path)?)
        {
            return Ok(None);
        }
        return Err(format!("git status failed ({}): {error}", out.status));
    }
    let is_worktree = if has_metadata_file {
        let remaining = GIT_PROBE_TIMEOUT
            .checked_sub(start.elapsed())
            .filter(|remaining| !remaining.is_zero())
            .ok_or("git observation timed out before worktree discovery")?;
        let entries = super::list_worktrees(path, remaining)?;
        if entries.is_empty() {
            return Err("git worktree list did not report a repository".into());
        }
        let root = super::canonicalize_path(path);
        entries.iter().any(|entry| {
            !entry.info.is_primary && super::canonicalize_path(&entry.info.path) == root
        })
    } else {
        false
    };
    Ok(Some(parse_git_status_v2(&out.stdout, is_worktree)))
}

fn has_repository_marker(path: &Path) -> Result<bool, String> {
    let path = path.canonicalize().map_err(|error| error.to_string())?;
    // A damaged .git entry can make Git report the same error as a plain directory.
    // An empty directory alone contains no evidence of Git metadata.
    for dir in path.ancestors() {
        let marker = dir.join(".git");
        match marker.symlink_metadata() {
            Ok(metadata) => {
                let is_directory = metadata.is_dir()
                    || metadata.is_symlink()
                        && marker.metadata().is_ok_and(|target| target.is_dir());
                if !is_directory {
                    return Ok(true);
                }
                let first_entry = std::fs::read_dir(marker)
                    .and_then(|mut entries| entries.next().transpose())
                    .map_err(|error| error.to_string())?;
                if first_entry.is_some() {
                    return Ok(true);
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(false)
}

/// Queries [`GitWorkspaceStatus`] for `path` with a 2s timeout, returning `None` if not a git repo.
#[cfg(test)]
pub fn git_workspace_status(path: &Path) -> Option<GitWorkspaceStatus> {
    git_workspace_status_and_branch(path).map(|(status, _)| status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_observation_does_not_refresh_the_repository_index() {
        let temp = tempfile::tempdir().unwrap();
        let repo = super::super::tests::init_temp_repo(temp.path(), "repo");
        let index = repo.join(".git/index");
        let before = std::fs::read(&index).unwrap();
        // Change only the tracked file's stat data.
        std::fs::OpenOptions::new()
            .write(true)
            .open(repo.join("README.md"))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000))
            .unwrap();

        let (status, branch) = probe_git_status_and_branch(&repo).unwrap();
        assert!(!status.unwrap().dirty);
        assert_eq!(branch.as_deref(), Some("main"));
        assert_eq!(std::fs::read(&index).unwrap(), before);

        let ordinary = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["status", "--porcelain=v2", "--branch"])
            .env("GIT_OPTIONAL_LOCKS", "1")
            .output()
            .unwrap();
        assert!(ordinary.status.success());
        assert_ne!(
            std::fs::read(&index).unwrap(),
            before,
            "ordinary status refreshes this fixture's index"
        );
    }

    #[test]
    fn git_runtime_probe_ignores_an_empty_git_directory_in_an_ancestor() {
        let temp = tempfile::tempdir().unwrap();
        let unrelated_marker = temp.path().join(".git");
        let nested = temp.path().join("plain/nested");
        std::fs::create_dir(&unrelated_marker).unwrap();
        std::fs::create_dir_all(&nested).unwrap();

        assert_eq!(probe_git_status_and_branch(&nested).unwrap(), (None, None));

        #[cfg(unix)]
        {
            let target = temp.path().join("unrelated-metadata");
            std::fs::rename(&unrelated_marker, &target).unwrap();
            std::os::unix::fs::symlink(&target, &unrelated_marker).unwrap();
            assert_eq!(probe_git_status_and_branch(&nested).unwrap(), (None, None));

            std::fs::remove_dir(target).unwrap();
            assert!(probe_git_status_and_branch(&nested).is_err());
        }
    }

    #[test]
    fn git_runtime_probe_distinguishes_absence_from_index_error() {
        let temp = tempfile::tempdir().unwrap();
        let plain = temp.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        assert_eq!(probe_git_status_and_branch(&plain).unwrap(), (None, None));

        let repo = super::super::tests::init_temp_repo(temp.path(), "repo");
        let (status, branch) = probe_git_status_and_branch(&repo).unwrap();
        assert!(status.is_some());
        assert_eq!(branch.as_deref(), Some("main"));
        std::fs::write(repo.join(".git/index"), "broken").unwrap();
        assert!(
            probe_git_status_and_branch(&repo)
                .unwrap_err()
                .contains("index file smaller than expected")
        );
        let nested = repo.join("nested");
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "broken\n").unwrap();
        assert!(probe_git_status_and_branch(&nested).is_err());
        std::fs::rename(repo.join(".git"), repo.join("saved-git")).unwrap();
        assert_eq!(probe_git_status_and_branch(&nested).unwrap(), (None, None));
    }

    #[test]
    fn parses_git_status_v2_ahead_behind_and_dirty_lines() {
        let clean = "\
# branch.oid 1111111111111111111111111111111111111111\n\
# branch.head feat/v0.0.3\n\
# branch.upstream origin/feat/v0.0.3\n\
# branch.ab +3 -2\n";
        let clean = parse_git_status_v2(clean, true);
        assert!(clean.upstream);
        assert_eq!(clean.changes, 0);
        assert_eq!(
            (clean.status, clean.branch),
            (
                GitWorkspaceStatus {
                    is_worktree: true,
                    dirty: false,
                    ahead: 3,
                    behind: 2,
                },
                Some("feat/v0.0.3".to_string()),
            )
        );

        let dirty = "\
# branch.oid 1111111111111111111111111111111111111111\n\
# branch.head (detached)\n\
1 .M N... 100644 100644 100644 abc def src/lib.rs\n\
? untracked.txt\n";
        let dirty = parse_git_status_v2(dirty, false);
        assert!(!dirty.upstream);
        assert_eq!(dirty.changes, 2);
        assert_eq!(
            (dirty.status, dirty.branch),
            (
                GitWorkspaceStatus {
                    is_worktree: false,
                    dirty: true,
                    ahead: 0,
                    behind: 0,
                },
                None,
            )
        );
    }
}
