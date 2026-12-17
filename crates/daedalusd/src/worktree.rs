mod failure_context;
mod git_command;
mod observation;
mod placement;
pub(crate) use placement::{create_reviewed, preview_target};

#[cfg(test)]
pub use failure_context::git_failure_context;
pub(crate) use failure_context::workspace_git_failure_context;
use git_command::{GIT_TIMEOUT, run_git_with_timeout_for};
pub(crate) use git_command::{GitOutput, run_git_with_timeout};
#[cfg(test)]
pub use observation::git_workspace_status;
pub(crate) use observation::{
    GitObservation, check_worktree_index, check_worktree_status, git_observation,
    probe_git_status_and_branch,
};
pub use observation::{current_branch, git_workspace_status_and_branch};

use daedalus_proto::GitWorktreeInfo;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum WorktreeError {
    #[error("refusing to remove primary repository checkout: {0}")]
    PrimaryCheckout(PathBuf),
    #[error("path is not a linked git worktree: {0}")]
    NotAWorktree(PathBuf),
    #[error("worktree has uncommitted changes (use force to remove): {0}")]
    DirtyWorktree(PathBuf),
    #[error("worktree is locked (unlock it before removing): {0}")]
    LockedWorktree(PathBuf),
    #[error("git command failed: {0}")]
    GitFailed(String),
}

fn resolve_worktrees_dir(
    daedalus_dir: Option<&str>,
    xdg_data_home: Option<&str>,
    home: Option<&str>,
) -> PathBuf {
    if let Some(dir) = daedalus_dir
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }
    if let Some(xdg) = xdg_data_home
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("daedalus").join("worktrees");
    }
    if let Some(home_dir) = home
        && !home_dir.is_empty()
    {
        return PathBuf::from(home_dir)
            .join(".local")
            .join("share")
            .join("daedalus")
            .join("worktrees");
    }
    std::env::temp_dir().join("daedalus-worktrees")
}

/// Returns the default base directory where Daedalus creates managed Git worktrees.
pub fn default_worktrees_dir() -> PathBuf {
    resolve_worktrees_dir(
        std::env::var("DAEDALUS_WORKTREES_DIR").ok().as_deref(),
        std::env::var("XDG_DATA_HOME").ok().as_deref(),
        std::env::var("HOME").ok().as_deref(),
    )
}

/// Validates a branch name and converts it into a safe single-component directory slug.
pub fn sanitize_slug(branch: &str) -> Result<String, String> {
    if branch.is_empty() {
        return Err("branch name cannot be empty".to_string());
    }
    if branch.contains("..") {
        return Err("branch name cannot contain '..'".to_string());
    }
    if branch.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("branch name cannot contain control characters or whitespace".to_string());
    }

    let mapped: String = branch
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();

    let slug = mapped.trim_matches('-');
    if slug.is_empty() || slug == "." {
        return Err(format!(
            "branch name '{branch}' does not produce a valid directory slug"
        ));
    }

    Ok(slug.to_string())
}

fn canonicalize_path(path: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    daedalus_proto::strip_windows_verbatim_prefix(resolved)
}

struct WorktreeEntry {
    info: GitWorktreeInfo,
    locked: bool,
}

fn parse_worktree_porcelain(output: &str) -> Vec<WorktreeEntry> {
    #[derive(Default)]
    struct Stanza {
        path: Option<PathBuf>,
        head: String,
        branch: Option<String>,
        is_detached: bool,
        locked: bool,
    }

    let mut stanzas = Vec::new();
    let mut current = Stanza::default();

    let flush = |stanzas: &mut Vec<Stanza>, current: &mut Stanza| {
        if let Some(path) = current.path.take() {
            stanzas.push(Stanza {
                path: Some(path),
                head: std::mem::take(&mut current.head),
                branch: current.branch.take(),
                is_detached: std::mem::take(&mut current.is_detached),
                locked: std::mem::take(&mut current.locked),
            });
        } else {
            *current = Stanza::default();
        }
    };

    for line in output.split('\0') {
        if line.is_empty() {
            flush(&mut stanzas, &mut current);
            continue;
        }
        if let Some(path) = line.strip_prefix("worktree ") {
            if current.path.is_some() {
                flush(&mut stanzas, &mut current);
            }
            current.path = Some(PathBuf::from(path));
        } else if let Some(head) = line.strip_prefix("HEAD ") {
            current.head = head.to_string();
        } else if let Some(branch_ref) = line.strip_prefix("branch ") {
            let name = branch_ref.strip_prefix("refs/heads/").unwrap_or(branch_ref);
            current.branch = Some(name.to_string());
        } else if line == "detached" {
            current.is_detached = true;
        } else if line == "locked" || line.starts_with("locked ") {
            current.locked = true;
        }
    }
    flush(&mut stanzas, &mut current);

    stanzas
        .into_iter()
        .enumerate()
        .filter_map(|(idx, s)| {
            Some(WorktreeEntry {
                locked: s.locked,
                info: GitWorktreeInfo {
                    path: s.path?,
                    branch: s.branch,
                    head: s.head,
                    is_primary: idx == 0,
                    is_detached: s.is_detached,
                },
            })
        })
        .collect()
}

/// Discovers Git worktrees for the repository containing `repo_dir`.
///
/// Returns `Ok(Vec::new())` if `repo_dir` is not inside a Git repository.
pub fn discover_worktrees(repo_dir: &Path) -> Result<Vec<GitWorktreeInfo>, String> {
    Ok(list_worktrees(repo_dir, GIT_TIMEOUT)?
        .into_iter()
        .map(|entry| entry.info)
        .collect())
}

/// All linked worktrees resolve to the same canonical primary checkout.
pub(crate) fn primary_checkout(repo_dir: &Path) -> Option<PathBuf> {
    resolve_primary_checkout(repo_dir).ok().flatten()
}

fn resolve_primary_checkout(repo_dir: &Path) -> Result<Option<PathBuf>, String> {
    Ok(discover_worktrees(repo_dir)?
        .into_iter()
        .find(|entry| entry.is_primary)
        .map(|entry| canonicalize_path(&entry.path)))
}

fn list_worktrees(repo_dir: &Path, timeout: Duration) -> Result<Vec<WorktreeEntry>, String> {
    if !repo_dir.is_dir() {
        return Err(format!(
            "repository path is not a directory: {}",
            repo_dir.display()
        ));
    }

    let args = [
        OsStr::new("worktree"),
        OsStr::new("list"),
        OsStr::new("--porcelain"),
        OsStr::new("-z"),
    ];
    let out = run_git_with_timeout_for(repo_dir, &args, timeout)?;
    if !out.status.success() {
        let stderr_lower = out.stderr.to_ascii_lowercase();
        if stderr_lower.contains("not a git repository")
            || stderr_lower.contains("must be run in a work tree")
        {
            return Ok(Vec::new());
        }
        return Err(format!("git worktree list failed: {}", out.stderr.trim()));
    }

    if out.stdout_was_lossy {
        return Err(
            "Git worktree list contains invalid UTF-8. Cannot identify checkouts safely.".into(),
        );
    }
    Ok(parse_worktree_porcelain(&out.stdout))
}

/// Creates a new Git worktree for `branch` under `<base_dir>/<repo_name>/<slug>` and returns its metadata.
#[cfg(test)]
pub fn create_worktree(
    repo_dir: &Path,
    branch: &str,
    create_branch: bool,
    base_dir: &Path,
) -> Result<GitWorktreeInfo, String> {
    create_worktree_for_registration(repo_dir, branch, create_branch, base_dir)
        .map(|created| created.info)
}

pub(crate) struct CreatedWorktree {
    pub(crate) info: GitWorktreeInfo,
    pub(crate) canonical_target: PathBuf,
    primary_root: PathBuf,
    new_branch: Option<CreatedBranch>,
}

struct CreatedBranch {
    name: String,
    start: Option<String>,
}

pub(crate) fn create_worktree_for_registration(
    repo_dir: &Path,
    branch: &str,
    create_branch: bool,
    base_dir: &Path,
) -> Result<CreatedWorktree, String> {
    create_checked_worktree(repo_dir, branch, create_branch, base_dir, None)
}

pub(crate) fn preview_worktree(
    repo_dir: &Path,
    branch: &str,
    base_dir: &Path,
) -> Result<PathBuf, String> {
    Ok(prepare_worktree_target(repo_dir, branch, base_dir)?.path)
}

pub(crate) fn create_checked_worktree(
    repo_dir: &Path,
    branch: &str,
    create_branch: bool,
    base_dir: &Path,
    expected: Option<&Path>,
) -> Result<CreatedWorktree, String> {
    let target = prepare_worktree_target(repo_dir, branch, base_dir)?;
    if expected.is_some_and(|path| path != target.path) {
        return Err("Worktree location changed. Review the destination again.".into());
    }
    if !create_branch && !local_branch_exists(&target.repo_root, branch)? {
        return Err(format!("Local branch '{branch}' does not exist."));
    }
    create_prepared(target, branch, create_branch, None)
}

fn local_branch_exists(repo: &Path, branch: &str) -> Result<bool, String> {
    let reference = format!("refs/heads/{branch}");
    let out = run_git_with_timeout(
        repo,
        &[
            OsStr::new("show-ref"),
            OsStr::new("--verify"),
            OsStr::new("--quiet"),
            OsStr::new(&reference),
        ],
    )?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!(
            "Cannot inspect branch '{branch}': {}",
            out.stderr.trim()
        )),
    }
}

fn create_prepared(
    target: WorktreeTarget,
    branch: &str,
    create_branch: bool,
    commit: Option<&str>,
) -> Result<CreatedWorktree, String> {
    let parent_dir = target.path.parent().expect("target has a parent");
    std::fs::create_dir_all(parent_dir).map_err(|e| {
        format!(
            "failed to create worktree directory {}: {e}",
            parent_dir.display()
        )
    })?;
    if commit.is_some()
        && (canonicalize_path(parent_dir) != parent_dir
            || target.path.try_exists().map_err(|e| e.to_string())?
            || target.path.is_symlink())
    {
        return Err("Worktree location changed. Review the destination again.".into());
    }
    let new_branch = add_worktree(
        &target.repo_root,
        &target.path,
        branch,
        create_branch,
        commit,
    )
    .map_err(|error| describe_failed_worktree_add(&target, error))?;
    confirm_created_worktree(target, branch, new_branch)
}

struct WorktreeTarget {
    repo_root: PathBuf,
    primary_root: PathBuf,
    path: PathBuf,
}

fn prepare_worktree_target(
    repo_dir: &Path,
    branch: &str,
    base_dir: &Path,
) -> Result<WorktreeTarget, String> {
    prepare_destination(repo_dir, branch, base_dir, None)
}

fn prepare_destination(
    repo_dir: &Path,
    branch: &str,
    base_dir: &Path,
    exact: Option<&Path>,
) -> Result<WorktreeTarget, String> {
    if !repo_dir.is_dir() {
        return Err(format!(
            "repository path is not a directory: {}",
            repo_dir.display()
        ));
    }
    if branch.starts_with('-') {
        return Err("branch name cannot start with '-'".to_string());
    }
    let toplevel_args = [OsStr::new("rev-parse"), OsStr::new("--show-toplevel")];
    let toplevel_out = run_git_with_timeout(repo_dir, &toplevel_args)?;
    if !toplevel_out.status.success() {
        return Err(format!(
            "failed to resolve git repository root: {}",
            toplevel_out.stderr.trim()
        ));
    }

    if toplevel_out.stdout_was_lossy {
        return Err("Git returned a source checkout path with invalid UTF-8.".into());
    }
    // Git appends one line ending. On Unix every preceding CR or LF belongs to the path.
    let root = toplevel_out
        .stdout
        .strip_suffix('\n')
        .ok_or("Incomplete Git checkout path.")?;
    #[cfg(windows)]
    let root = root.strip_suffix('\r').unwrap_or(root);
    let repo_root_raw = PathBuf::from(root);
    let repo_root = repo_root_raw
        .canonicalize()
        .map(daedalus_proto::strip_windows_verbatim_prefix)
        .map_err(|error| format!("Cannot resolve the source checkout: {error}"))?;
    let primary_root = resolve_primary_checkout(&repo_root)?.unwrap_or_else(|| repo_root.clone());
    let repo_name = primary_root
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| {
            format!(
                "failed to determine repository name from {}",
                primary_root.display()
            )
        })?;

    let (parent_dir, leaf) = match exact {
        Some(path) => {
            if !path.is_absolute()
                || path
                    .components()
                    .any(|c| c == std::path::Component::ParentDir)
            {
                return Err(
                    "Use an absolute checkout path without '..' on the daemon host.".into(),
                );
            }
            let name = path
                .file_name()
                .ok_or("Choose a checkout folder below the filesystem root.")?;
            (path.parent().unwrap().to_owned(), name.to_owned())
        }
        None => (base_dir.join(repo_name), sanitize_slug(branch)?.into()),
    };
    // A preview must not create even an empty directory. Check the nearest
    // existing ancestor and repeat this check when the person submits.
    let ancestor = parent_dir
        .ancestors()
        .find(|path| path.exists() || path.is_symlink())
        .unwrap_or(Path::new("."));
    let writable = ancestor
        .metadata()
        .is_ok_and(|meta| meta.is_dir() && !meta.permissions().readonly());
    #[cfg(unix)]
    let writable = writable
        && nix::unistd::access(
            ancestor,
            nix::unistd::AccessFlags::W_OK | nix::unistd::AccessFlags::X_OK,
        )
        .is_ok();
    if !writable {
        return Err(format!(
            "failed to create worktree directory · choose a writable folder instead of {}",
            ancestor.display()
        ));
    }
    let resolved =
        canonicalize_path(ancestor).join(parent_dir.strip_prefix(ancestor).unwrap_or(&parent_dir));
    let target = resolved.join(leaf);
    if target.exists() || target.is_symlink() {
        return Err(format!(
            "worktree target directory already exists: {}",
            target.display()
        ));
    }
    Ok(WorktreeTarget {
        repo_root,
        primary_root,
        path: target,
    })
}

fn add_worktree(
    repo_root: &Path,
    target: &Path,
    branch: &str,
    create_branch: bool,
    commit: Option<&str>,
) -> Result<Option<CreatedBranch>, String> {
    // Record the original tip before hooks or another Git process can change the new branch.
    let new_branch = create_branch.then(|| CreatedBranch {
        name: branch.to_owned(),
        start: commit.map(str::to_owned).or_else(|| {
            run_git_with_timeout(
                repo_root,
                &[
                    OsStr::new("rev-parse"),
                    OsStr::new("--verify"),
                    OsStr::new("HEAD"),
                ],
            )
            .ok()
            .filter(|out| out.status.success())
            .map(|out| out.stdout.trim().to_owned())
        }),
    });
    let add_out = if create_branch {
        let mut args = vec![
            OsStr::new("worktree"),
            OsStr::new("add"),
            OsStr::new("-b"),
            OsStr::new(branch),
            OsStr::new("--"),
            target.as_os_str(),
        ];
        args.extend(commit.map(OsStr::new));
        run_git_with_timeout(repo_root, &args)?
    } else {
        let args = [
            OsStr::new("worktree"),
            OsStr::new("add"),
            OsStr::new("--"),
            target.as_os_str(),
            OsStr::new(branch),
        ];
        run_git_with_timeout(repo_root, &args)?
    };

    if !add_out.status.success() {
        return Err(format!(
            "git worktree add failed ({}): {}",
            add_out.status,
            add_out.stderr.trim()
        ));
    }
    Ok(new_branch)
}

fn find_added_worktree(
    repo_root: &Path,
    canonical_target: &Path,
) -> Result<Option<GitWorktreeInfo>, String> {
    Ok(discover_worktrees(repo_root)?
        .into_iter()
        .find(|worktree| canonicalize_path(&worktree.path) == canonical_target))
}

fn describe_failed_worktree_add(target: &WorktreeTarget, error: String) -> String {
    let path = target.path.display();
    match find_added_worktree(&target.repo_root, &canonicalize_path(&target.path)) {
        Ok(Some(worktree)) => {
            let branch = worktree
                .branch
                .map(|branch| format!(" on branch '{branch}'"))
                .unwrap_or_default();
            format!(
                "{error}. Git still lists a checkout at {path}{branch}. Inspect it with git worktree list, then open the checkout or clean it up before retrying"
            )
        }
        Ok(None) if !target.path.exists() => error,
        Ok(None) | Err(_) => {
            format!(
                "{error}. A checkout may remain at {path}. Inspect it with git worktree list before retrying"
            )
        }
    }
}

fn confirm_created_worktree(
    target: WorktreeTarget,
    branch: &str,
    new_branch: Option<CreatedBranch>,
) -> Result<CreatedWorktree, String> {
    let canonical_target = canonicalize_path(&target.path);
    let recovery = || {
        format!(
            "git added the checkout at {}. Inspect it with git worktree list before retrying",
            target.path.display()
        )
    };
    let info = find_added_worktree(&target.repo_root, &canonical_target)
        .map_err(|error| format!("{error}. {}", recovery()))?
        .ok_or_else(|| {
            format!(
                "created worktree was not found in git worktree list. {}",
                recovery()
            )
        })?;
    // A successful post-checkout hook can change HEAD. Preserve the checkout for inspection.
    if info.is_detached || info.branch.as_deref() != Some(branch) {
        return Err(format!(
            "Expected branch '{branch}', found {}. {}",
            info.branch.as_deref().unwrap_or("detached HEAD"),
            recovery()
        ));
    }
    Ok(CreatedWorktree {
        info,
        canonical_target,
        primary_root: target.primary_root,
        new_branch,
    })
}

impl CreatedWorktree {
    /// Compensates for failed registration, preserving changes made since Git added the checkout.
    pub(crate) fn rollback(self) -> Result<(), String> {
        let path = &self.info.path;
        if canonicalize_path(path) != self.canonical_target
            || canonicalize_path(
                &validate_worktree_removal(path, false).map_err(|e| e.to_string())?,
            ) != self.primary_root
            || !discover_worktrees(&self.primary_root)?.contains(&self.info)
            || self.new_branch.as_ref().is_some_and(|branch| {
                branch.start.as_ref() != Some(&self.info.head)
                    || Some(&branch.name) != self.info.branch.as_ref()
            })
        {
            return Err("the checkout no longer matches the one created by this request".into());
        }

        // Git's non-forced removal permits ignored files. Preserve those too.
        let status = run_git_with_timeout(
            path,
            &[
                OsStr::new("--no-optional-locks"),
                OsStr::new("status"),
                OsStr::new("--porcelain"),
                OsStr::new("--untracked-files=all"),
                OsStr::new("--ignored=matching"),
                OsStr::new("--ignore-submodules=none"),
            ],
        )?;
        check_worktree_status(&status)?;
        if !status.stdout.is_empty() {
            return Err("the checkout contains local files or changes".into());
        }

        remove_worktree(path, false).map_err(|e| e.to_string())?;
        if let Some(CreatedBranch { name: branch, .. }) = self.new_branch {
            if discover_worktrees(&self.primary_root)?
                .iter()
                .any(|worktree| worktree.branch.as_deref() == Some(&branch))
            {
                return Err(format!("branch {branch} is now checked out elsewhere"));
            }
            let branch_ref = format!("refs/heads/{branch}");
            // Compare the tip atomically so an updated branch is never discarded.
            let removed = run_git_with_timeout(
                &self.primary_root,
                &[
                    OsStr::new("update-ref"),
                    OsStr::new("--no-deref"),
                    OsStr::new("-d"),
                    OsStr::new(&branch_ref),
                    OsStr::new(&self.info.head),
                ],
            )?;
            if !removed.status.success() {
                return Err(format!(
                    "could not roll back branch {branch}: {}",
                    removed.stderr.trim()
                ));
            }
        }
        Ok(())
    }
}

/// Validates that `path` is a linked secondary worktree (never the primary checkout) and returns
/// the primary repository directory path so removal can run from it.
pub fn validate_worktree_removal(path: &Path, force: bool) -> Result<PathBuf, WorktreeError> {
    if !path.is_dir() {
        return Err(WorktreeError::NotAWorktree(path.to_path_buf()));
    }

    let dot_git = path.join(".git");
    if dot_git.is_dir() {
        return Err(WorktreeError::PrimaryCheckout(path.to_path_buf()));
    }
    if !dot_git.is_file() {
        return Err(WorktreeError::NotAWorktree(path.to_path_buf()));
    }

    let worktrees = list_worktrees(path, GIT_TIMEOUT).map_err(WorktreeError::GitFailed)?;
    let canon_path = canonicalize_path(path);
    let matched = worktrees
        .iter()
        .find(|wt| canonicalize_path(&wt.info.path) == canon_path);
    match matched {
        Some(wt) if wt.info.is_primary => {
            return Err(WorktreeError::PrimaryCheckout(path.to_path_buf()));
        }
        Some(wt) if wt.locked => return Err(WorktreeError::LockedWorktree(path.to_owned())),
        Some(_) => {}
        None => {
            return Err(WorktreeError::NotAWorktree(path.to_path_buf()));
        }
    }

    let primary_repo = worktrees
        .iter()
        .find(|wt| wt.info.is_primary)
        .map(|wt| wt.info.path.clone())
        .ok_or_else(|| WorktreeError::NotAWorktree(path.to_path_buf()))?;

    check_worktree_index(path).map_err(WorktreeError::GitFailed)?;
    if observation::git_worktree_is_dirty(path).map_err(WorktreeError::GitFailed)? && !force {
        return Err(WorktreeError::DirtyWorktree(path.to_path_buf()));
    }

    Ok(primary_repo)
}

/// Removes a linked secondary git worktree at `path`, refusing to remove a primary repo checkout.
pub fn remove_worktree(path: &Path, force: bool) -> Result<(), WorktreeError> {
    let primary_repo = validate_worktree_removal(path, force)?;
    let target = canonicalize_path(path);

    // Git runs its own status check. Keep late arrivals visible there too.
    let mut args = vec![
        OsStr::new("-c"),
        OsStr::new("status.showUntrackedFiles=all"),
        OsStr::new("worktree"),
        OsStr::new("remove"),
    ];
    if force {
        args.push(OsStr::new("--force"));
    }
    args.push(OsStr::new("--"));
    args.push(target.as_os_str());

    let out = run_git_with_timeout(&primary_repo, &args).map_err(WorktreeError::GitFailed)?;
    if !out.status.success() {
        let stderr_lower = out.stderr.to_ascii_lowercase();
        if !force && stderr_lower.contains("modified or untracked files") {
            return Err(WorktreeError::DirtyWorktree(path.to_path_buf()));
        }
        return Err(WorktreeError::GitFailed(format!(
            "git worktree remove failed: {}",
            out.stderr.trim()
        )));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use tempfile::TempDir;

    fn run_git_test(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("git should execute in test");
        assert!(
            output.status.success(),
            "git {:?} failed: stdout={}, stderr={}",
            args,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn git_status_only_marks_linked_checkouts_for_removal() {
        let temp = TempDir::new().unwrap();
        let primary = temp.path().join("primary");
        let metadata = temp.path().join("separate metadata");
        let linked = temp.path().join("linked");
        std::fs::create_dir(&primary).unwrap();
        run_git_test(
            &primary,
            &[
                "init",
                "-b",
                "main",
                "--separate-git-dir",
                metadata.to_str().unwrap(),
            ],
        );
        run_git_test(
            &primary,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.com",
                "commit",
                "--allow-empty",
                "-m",
                "initial",
            ],
        );
        run_git_test(
            &primary,
            &["worktree", "add", "--detach", linked.to_str().unwrap()],
        );

        assert!(primary.join(".git").is_file());
        assert!(linked.join(".git").is_file());
        assert!(!git_workspace_status(&primary).unwrap().is_worktree);
        assert!(git_workspace_status(&linked).unwrap().is_worktree);
        assert!(matches!(
            validate_worktree_removal(&primary, false),
            Err(WorktreeError::PrimaryCheckout(_) | WorktreeError::NotAWorktree(_))
        ));
        assert!(validate_worktree_removal(&linked, false).is_ok());
    }

    pub(super) fn init_temp_repo(parent: &Path, name: &str) -> PathBuf {
        let repo = parent.join(name);
        std::fs::create_dir_all(&repo).unwrap();
        run_git_test(&repo, &["init", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "# test\n").unwrap();
        run_git_test(&repo, &["add", "README.md"]);
        run_git_test(
            &repo,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-m",
                "initial commit",
            ],
        );
        repo
    }

    #[test]
    fn resolves_default_worktrees_dir_in_precedence_order() {
        assert_eq!(
            resolve_worktrees_dir(Some("/custom/wt"), Some("/xdg"), Some("/home/u")),
            PathBuf::from("/custom/wt")
        );
        assert_eq!(
            resolve_worktrees_dir(Some(""), Some("/xdg"), Some("/home/u")),
            PathBuf::from("/xdg/daedalus/worktrees")
        );
        assert_eq!(
            resolve_worktrees_dir(None, Some(""), Some("/home/u")),
            PathBuf::from("/home/u/.local/share/daedalus/worktrees")
        );
        assert_eq!(
            resolve_worktrees_dir(None, None, None),
            std::env::temp_dir().join("daedalus-worktrees")
        );
    }

    #[test]
    fn sanitizes_branch_slugs_and_rejects_invalid_inputs() {
        assert_eq!(sanitize_slug("feat/auth").unwrap(), "feat-auth");
        assert_eq!(
            sanitize_slug("/feat/my_branch.v1/").unwrap(),
            "feat-my_branch.v1"
        );
        assert_eq!(
            sanitize_slug("--leading-and-trailing--").unwrap(),
            "leading-and-trailing"
        );
        assert_eq!(sanitize_slug("fix/issue@42").unwrap(), "fix-issue-42");

        assert!(sanitize_slug("").is_err());
        assert!(sanitize_slug("..").is_err());
        assert!(sanitize_slug("feat/../main").is_err());
        assert!(sanitize_slug("feat auth").is_err());
        assert!(sanitize_slug("feat\tauth").is_err());
        assert!(sanitize_slug("feat\nauth").is_err());
        assert!(sanitize_slug("feat\x00auth").is_err());
        assert!(sanitize_slug("///").is_err());
        assert!(sanitize_slug("---").is_err());
        assert!(sanitize_slug(".").is_err());
    }

    #[test]
    fn parses_git_worktree_porcelain_stanzas() {
        let porcelain = "\
worktree /repos/app\0\
HEAD 1111111111111111111111111111111111111111\0\
branch refs/heads/main\0\
\0\
worktree /worktrees/app/feat-auth\0\
HEAD 2222222222222222222222222222222222222222\0\
branch refs/heads/feat/auth\0\
locked manual reason\0\
\0\
worktree /worktrees/app/detached dir\0\
HEAD 3333333333333333333333333333333333333333\0\
detached\0";

        let entries = parse_worktree_porcelain(porcelain);
        assert!(entries[1].locked);
        let parsed: Vec<_> = entries.into_iter().map(|entry| entry.info).collect();
        assert_eq!(parsed.len(), 3);
        assert_eq!(
            parsed[0],
            GitWorktreeInfo {
                path: PathBuf::from("/repos/app"),
                branch: Some("main".to_string()),
                head: "1111111111111111111111111111111111111111".to_string(),
                is_primary: true,
                is_detached: false,
            }
        );
        assert_eq!(
            parsed[1],
            GitWorktreeInfo {
                path: PathBuf::from("/worktrees/app/feat-auth"),
                branch: Some("feat/auth".to_string()),
                head: "2222222222222222222222222222222222222222".to_string(),
                is_primary: false,
                is_detached: false,
            }
        );
        assert_eq!(
            parsed[2],
            GitWorktreeInfo {
                path: PathBuf::from("/worktrees/app/detached dir"),
                branch: None,
                head: "3333333333333333333333333333333333333333".to_string(),
                is_primary: false,
                is_detached: true,
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn discovers_linked_worktree_with_newline_and_carriage_return_in_path() {
        let dir = TempDir::new().unwrap();
        let repo = init_temp_repo(dir.path(), "repo");
        let linked = dir.path().join("linked worktree\nwith carriage return\r");
        let linked_arg = linked.to_str().unwrap();
        run_git_test(&repo, &["worktree", "add", "--detach", "--", linked_arg]);
        run_git_test(
            &repo,
            &["worktree", "lock", "--reason", "one\ntwo", linked_arg],
        );
        let discovered = discover_worktrees(&repo).unwrap();
        assert_eq!(discovered.len(), 2);
        assert!(discovered[0].is_primary);
        assert_eq!(discovered[1].path, canonicalize_path(&linked));
        assert!(discovered[1].is_detached);
        assert!(matches!(
            validate_worktree_removal(&linked, false),
            Err(WorktreeError::LockedWorktree(_))
        ));
    }

    #[test]
    fn discover_worktrees_returns_empty_for_non_git_directory() {
        let dir = TempDir::new().unwrap();
        let worktrees = discover_worktrees(dir.path()).unwrap();
        assert!(worktrees.is_empty());
        assert_eq!(current_branch(dir.path()), None);
    }

    #[test]
    fn discovers_and_creates_worktrees_for_new_and_existing_branches() {
        let root = TempDir::new().unwrap();
        let base_dir = TempDir::new().unwrap();
        let repo = init_temp_repo(root.path(), "my-app");
        let canon_repo = std::fs::canonicalize(&repo).unwrap();

        assert_eq!(current_branch(&repo), Some("main".to_string()));

        let initial = discover_worktrees(&repo).unwrap();
        assert_eq!(initial.len(), 1);
        assert_eq!(std::fs::canonicalize(&initial[0].path).unwrap(), canon_repo);
        assert_eq!(initial[0].branch, Some("main".to_string()));
        assert!(!initial[0].head.is_empty());
        assert!(initial[0].is_primary);
        assert!(!initial[0].is_detached);

        // Create worktree with a brand new branch
        let created_new = create_worktree(&repo, "feat/auth", true, base_dir.path()).unwrap();
        assert_eq!(
            primary_checkout(&created_new.path),
            Some(canonicalize_path(&repo))
        );
        assert!(!created_new.is_primary);
        assert!(!created_new.is_detached);
        assert_eq!(created_new.branch, Some("feat/auth".to_string()));
        assert_eq!(
            std::fs::canonicalize(&created_new.path).unwrap(),
            std::fs::canonicalize(base_dir.path().join("my-app").join("feat-auth")).unwrap()
        );
        assert_eq!(
            current_branch(&created_new.path),
            Some("feat/auth".to_string())
        );

        // Create an existing branch without checking it out in primary, then attach worktree
        run_git_test(&repo, &["branch", "hotfix/login"]);
        let created_existing =
            create_worktree(&repo, "hotfix/login", false, base_dir.path()).unwrap();
        assert!(!created_existing.is_primary);
        assert!(!created_existing.is_detached);
        assert_eq!(created_existing.branch, Some("hotfix/login".to_string()));
        assert_eq!(
            std::fs::canonicalize(&created_existing.path).unwrap(),
            std::fs::canonicalize(base_dir.path().join("my-app").join("hotfix-login")).unwrap()
        );

        let all = discover_worktrees(&repo).unwrap();
        assert_eq!(all.len(), 3);
        assert!(all[0].is_primary);
        assert!(!all[1].is_primary);
        assert!(!all[2].is_primary);

        // Reject duplicate target and leading dash branch
        assert!(create_worktree(&repo, "feat/auth", true, base_dir.path()).is_err());
        assert!(create_worktree(&repo, "-bad-flag", true, base_dir.path()).is_err());

        // Detached HEAD returns None for current_branch and is_detached = true in discovery
        run_git_test(&created_existing.path, &["checkout", "--detach"]);
        assert_eq!(current_branch(&created_existing.path), None);
        let after_detach = discover_worktrees(&repo).unwrap();
        let detached_entry = after_detach
            .iter()
            .find(|wt| {
                std::fs::canonicalize(&wt.path).unwrap()
                    == std::fs::canonicalize(&created_existing.path).unwrap()
            })
            .unwrap();
        assert!(detached_entry.is_detached);
        assert_eq!(detached_entry.branch, None);
    }

    #[test]
    fn existing_worktree_branch_cannot_be_a_tag() {
        let root = TempDir::new().unwrap();
        let repo = init_temp_repo(root.path(), "repo");
        run_git_test(&repo, &["tag", "release"]);
        let base = root.path().join("worktrees");
        let error = create_worktree(&repo, "release", false, &base).unwrap_err();
        assert!(
            error.contains("Local branch 'release' does not exist"),
            "{error}"
        );
        assert!(!base.exists());
        assert_eq!(discover_worktrees(&repo).unwrap().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn default_worktree_preserves_checkout_changed_by_successful_hook() {
        use std::os::unix::fs::PermissionsExt;

        for (create, args, expected) in
            [(true, "--detach", None), (false, "-b other", Some("other"))]
        {
            let root = TempDir::new().unwrap();
            let repo = init_temp_repo(root.path(), "repo");
            if !create {
                run_git_test(&repo, &["branch", "topic"]);
            }
            let hook = repo.join(".git/hooks/post-checkout");
            std::fs::write(&hook, format!("#!/bin/sh\ngit -c core.hooksPath=/dev/null checkout {args} && echo keep > hook-output\n")).unwrap();
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
            let base = root.path().join("worktrees");
            let target = base.join("repo/topic");
            let error = create_worktree(&repo, "topic", create, &base).unwrap_err();
            assert!(error.contains("topic"), "{error}");
            assert!(error.contains(target.to_str().unwrap()), "{error}");
            assert!(error.contains("git worktree list"), "{error}");
            assert_eq!(current_branch(&target).as_deref(), expected);
            assert_eq!(
                std::fs::read_to_string(target.join("hook-output")).unwrap(),
                "keep\n"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn worktree_source_keeps_trailing_line_breaks_distinct_from_sibling() {
        let root = TempDir::new().unwrap();
        let sibling = init_temp_repo(root.path(), "repo");
        let base = root.path().join("worktrees");
        for name in ["repo\r", "repo\n", "repo\r\n"] {
            let repo = init_temp_repo(root.path(), name);
            let created = create_worktree(&repo, "topic", true, &base).unwrap();
            assert_eq!(
                created.path,
                canonicalize_path(&base.join(name).join("topic"))
            );
            assert_eq!(
                primary_checkout(&created.path),
                Some(canonicalize_path(&repo))
            );
        }
        assert_eq!(discover_worktrees(&sibling).unwrap().len(), 1);
    }

    #[cfg(unix)]
    fn assert_lossy_git_paths_rejected(repo: &Path, base: &Path) {
        let error = create_worktree(repo, "topic", true, base).unwrap_err();
        assert_eq!(
            error,
            "Git returned a source checkout path with invalid UTF-8."
        );
        assert_eq!(
            discover_worktrees(repo).unwrap_err(),
            "Git worktree list contains invalid UTF-8. Cannot identify checkouts safely."
        );
        assert!(!base.exists());
    }

    #[cfg(unix)]
    #[test]
    fn worktree_rejects_lossy_git_paths_before_selecting_a_sibling() {
        use std::os::unix::fs::PermissionsExt;

        const ROOT: &str = "DAEDALUS_TEST_LOSSY_ROOT";
        if let Some(root) = std::env::var_os(ROOT) {
            let root = PathBuf::from(root);
            assert_lossy_git_paths_rejected(&root.join("repo"), &root.join("worktrees"));
            std::fs::write(root.join("checked"), []).unwrap();
            return;
        }

        // macOS rejects invalid UTF-8 filenames. Emit the bytes at the Git boundary
        // and keep the replacement-character sibling on disk.
        let root = TempDir::new().unwrap();
        let sibling = init_temp_repo(root.path(), "repo\u{fffd}");
        init_temp_repo(root.path(), "repo");
        let wrapper = root.path().join("git");
        std::fs::write(
            &wrapper,
            r#"#!/bin/sh
repo=$2
shift 2
case "$*" in
    "rev-parse --show-toplevel") printf '%s\377\n' "$repo" ;;
    "worktree list --porcelain -z") printf 'worktree %s\377\000branch refs/heads/main\000\000' "$repo" ;;
    *) exit 1 ;;
esac
"#,
        )
        .unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "worktree::tests::worktree_rejects_lossy_git_paths_before_selecting_a_sibling",
            ])
            .env("PATH", root.path())
            .env(ROOT, root.path())
            .output()
            .unwrap();
        assert!(
            output.status.success() && root.path().join("checked").exists(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(discover_worktrees(&sibling).unwrap().len(), 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn worktree_rejects_lossy_git_paths_on_disk() {
        use std::os::unix::ffi::OsStrExt;

        let root = TempDir::new().unwrap();
        let sibling = init_temp_repo(root.path(), "repo\u{fffd}");
        let repo = init_temp_repo(root.path(), "repo");
        let invalid = root.path().join(OsStr::from_bytes(b"repo\xff"));
        std::fs::rename(repo, &invalid).unwrap();
        assert_lossy_git_paths_rejected(&invalid, &root.path().join("worktrees"));
        assert_eq!(discover_worktrees(&sibling).unwrap().len(), 1);
    }

    #[test]
    fn create_rejects_invalid_roots_and_preserves_existing_targets_and_branches() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        assert!(
            create_worktree(&missing, "a", true, dir.path())
                .unwrap_err()
                .contains("not a directory")
        );
        assert!(
            discover_worktrees(&missing)
                .unwrap_err()
                .contains("not a directory")
        );
        assert!(current_branch(&missing).is_none());
        assert!(matches!(
            validate_worktree_removal(&missing, true),
            Err(WorktreeError::NotAWorktree(_))
        ));
        assert!(
            create_worktree(dir.path(), "a", true, dir.path())
                .unwrap_err()
                .contains("failed to resolve git repository root")
        );
        let repo = init_temp_repo(dir.path(), "repo");
        let base = dir.path().join("worktrees");
        let target = base.join("repo").join("topic");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("user-file"), "preserved").unwrap();
        let err = create_worktree(&repo, "topic", true, &base).unwrap_err();
        assert!(err.contains("already exists"), "{err}");
        assert_eq!(
            std::fs::read_to_string(target.join("user-file")).unwrap(),
            "preserved"
        );
        let err = create_worktree(&repo, "unknown-existing-branch", false, &base).unwrap_err();
        assert!(
            err.contains("Local branch 'unknown-existing-branch' does not exist"),
            "{err}"
        );
        let blocked_base = dir.path().join("regular-file");
        std::fs::write(&blocked_base, "keep").unwrap();
        assert!(
            create_worktree(&repo, "new", true, &blocked_base)
                .unwrap_err()
                .contains("failed to create worktree directory")
        );
        assert_eq!(discover_worktrees(&repo).unwrap().len(), 1);
    }

    #[test]
    fn worktree_exact_target_pins_the_commit_and_preserves_existing_branches() {
        use daedalus_proto::{WorktreeTarget as Request, actions_v2::BranchIntent};
        let root = TempDir::new().unwrap();
        let repo = init_temp_repo(root.path(), "sample");
        let parent = root.path().join("managed");
        let path = root.path().join("other folder/topic checkout");
        let first = discover_worktrees(&repo).unwrap()[0].head.clone();
        run_git_test(&repo, &["branch", "release"]);
        run_git_test(
            &repo,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "--allow-empty",
                "-m",
                "second",
            ],
        );
        let request = Request {
            base: Some("release".into()),
            path: Some(path.clone()),
            parent: None,
            intent: BranchIntent::Create,
        };
        let preview = preview_target(&repo, "topic", &parent, &request).unwrap();
        assert_eq!(
            preview.path,
            canonicalize_path(root.path()).join("other folder/topic checkout")
        );
        assert_eq!(preview.commit, first);
        assert!(!path.parent().unwrap().exists());
        run_git_test(&repo, &["branch", "-f", "release", "HEAD"]);
        assert!(create_reviewed(&repo, "topic", &parent, &request, &preview).is_err());
        assert!(!path.parent().unwrap().exists());
        run_git_test(&repo, &["branch", "-f", "release", "HEAD~1"]);
        let mut stale = preview.clone();
        stale.path = root.path().join("elsewhere");
        assert!(create_reviewed(&repo, "topic", &parent, &request, &stale).is_err());
        assert!(!path.parent().unwrap().exists());
        let created = create_reviewed(&repo, "topic", &parent, &request, &preview).unwrap();
        assert_eq!(created.info.head, first);
        assert_eq!(canonicalize_path(&path), created.canonical_target);
        assert!(preview_target(&repo, "other", &parent, &request).is_err());
        created.rollback().unwrap();
        assert!(!path.exists());
        assert!(preview_target(&repo, "topic", &parent, &request).is_ok());
        let existing = Request {
            base: None,
            intent: BranchIntent::Existing,
            ..request
        };
        let preview = preview_target(&repo, "release", &parent, &existing).unwrap();
        create_reviewed(&repo, "release", &parent, &existing, &preview)
            .unwrap()
            .rollback()
            .unwrap();
        assert_eq!(
            preview_target(&repo, "release", &parent, &existing)
                .unwrap()
                .commit,
            first
        );
        assert!(!parent.exists());
    }

    #[test]
    fn worktree_exact_target_accepts_a_unicode_branch_without_a_slug() {
        use daedalus_proto::{WorktreeTarget as Request, actions_v2::BranchIntent};
        let root = TempDir::new().unwrap();
        let repo = init_temp_repo(root.path(), "sample");
        let request = Request {
            base: None,
            path: Some(root.path().join("chosen checkout")),
            parent: None,
            intent: BranchIntent::Create,
        };
        let branch = "日本語";
        let preview = preview_target(&repo, branch, root.path(), &request).unwrap();
        let created = create_reviewed(&repo, branch, root.path(), &request, &preview).unwrap();
        assert_eq!(created.info.branch.as_deref(), Some(branch));
        assert_eq!(
            created.canonical_target,
            canonicalize_path(root.path()).join("chosen checkout")
        );
        created.rollback().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn worktree_exact_target_rejects_a_source_link_redirected_to_a_clone() {
        use daedalus_proto::{WorktreeTarget as Request, actions_v2::BranchIntent};
        use std::os::unix::fs::symlink;
        let root = TempDir::new().unwrap();
        let first = init_temp_repo(root.path(), "first");
        run_git_test(root.path(), &["clone", "first", "second"]);
        let second = root.path().join("second");
        let link = root.path().join("source");
        symlink(&first, &link).unwrap();
        let destination = root.path().join("new/checkout");
        let request = Request {
            base: None,
            path: Some(destination.clone()),
            parent: None,
            intent: BranchIntent::Create,
        };
        let preview = preview_target(&link, "topic", root.path(), &request).unwrap();
        assert_eq!(preview.source_root, canonicalize_path(&first));
        std::fs::remove_file(&link).unwrap();
        symlink(&second, &link).unwrap();
        let changed = preview_target(&link, "topic", root.path(), &request).unwrap();
        assert_eq!(changed.source_root, canonicalize_path(&second));
        assert_eq!(changed.path, preview.path);
        assert_eq!(changed.commit, preview.commit);
        assert!(create_reviewed(&link, "topic", root.path(), &request, &preview).is_err());
        assert!(!destination.parent().unwrap().exists());
        for repo in [first, second] {
            assert_eq!(discover_worktrees(&repo).unwrap().len(), 1);
            assert!(preview_target(&repo, "topic", root.path(), &request).is_ok());
        }
    }

    #[cfg(unix)]
    #[test]
    fn worktree_exact_target_rechecks_the_canonical_parent() {
        use daedalus_proto::{WorktreeTarget as Request, actions_v2::BranchIntent};
        use std::os::unix::fs::symlink;
        let root = TempDir::new().unwrap();
        let repo = init_temp_repo(root.path(), "sample");
        let first = root.path().join("first");
        let second = root.path().join("second");
        let link = root.path().join("link");
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        symlink(&first, &link).unwrap();
        let request = Request {
            base: None,
            path: Some(link.join("new/checkout")),
            parent: None,
            intent: BranchIntent::Create,
        };
        let preview = preview_target(&repo, "topic", root.path(), &request).unwrap();
        assert_eq!(preview.path, canonicalize_path(&first).join("new/checkout"));
        std::fs::remove_file(&link).unwrap();
        symlink(&second, &link).unwrap();
        assert!(create_reviewed(&repo, "topic", root.path(), &request, &preview).is_err());
        assert!(!first.join("new").exists());
        assert!(!second.join("new").exists());
    }

    #[test]
    fn worktree_exact_target_validates_inputs_before_making_directories() {
        use daedalus_proto::{WorktreeTarget as Request, actions_v2::BranchIntent};
        let root = TempDir::new().unwrap();
        let repo = init_temp_repo(root.path(), "sample");
        let parent = root.path().join("managed");
        let request = Request {
            base: None,
            path: None,
            parent: None,
            intent: BranchIntent::Create,
        };
        let preview = |req: &Request| preview_target(&repo, "feat/topic", &parent, req);
        assert_eq!(
            preview(&request).unwrap().path,
            canonicalize_path(root.path()).join("managed/sample/feat-topic")
        );
        for base in ["missing", "--help", "", "HEAD..HEAD", "HEAD:README.md"] {
            assert!(
                preview(&Request {
                    base: Some(base.into()),
                    ..request.clone()
                })
                .is_err()
            );
        }
        let existing = Request {
            intent: BranchIntent::Existing,
            base: Some("HEAD".into()),
            ..request.clone()
        };
        assert!(preview_target(&repo, "main", &parent, &existing).is_err());
        assert!(
            preview(&Request {
                path: Some("relative".into()),
                ..request.clone()
            })
            .is_err()
        );
        assert!(
            preview(&Request {
                path: Some(root.path().join("exact")),
                parent: Some(root.path().into()),
                ..request.clone()
            })
            .is_err()
        );
        #[cfg(not(windows))]
        assert!(
            preview(&Request {
                path: Some(r"C:\trees\checkout".into()),
                ..request.clone()
            })
            .is_err()
        );
        #[cfg(windows)]
        assert!(
            preview(&Request {
                path: Some(r"C:relative".into()),
                ..request.clone()
            })
            .is_err()
        );
        assert!(!parent.exists());
        std::fs::create_dir(&parent).unwrap();
        let original = parent.metadata().unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        std::fs::set_permissions(&parent, readonly).unwrap();
        let result = preview(&Request {
            path: Some(parent.join("exact")),
            ..request
        });
        std::fs::set_permissions(&parent, original).unwrap();
        assert!(result.is_err());
    }

    #[test]
    fn changed_destination_and_read_only_parent_do_not_create_checkouts() {
        let root = TempDir::new().unwrap();
        let repo = init_temp_repo(root.path(), "sample");
        let parent = root.path().join("old");
        std::fs::create_dir(&parent).unwrap();
        let expected = parent.join("sample/topic");
        let changed = root.path().join("new");
        let result = create_checked_worktree(&repo, "topic", true, &changed, Some(&expected));
        assert!(result.is_err());
        assert!(!changed.exists());
        let original = parent.metadata().unwrap().permissions();
        let mut permissions = original.clone();
        permissions.set_readonly(true);
        std::fs::set_permissions(&parent, permissions).unwrap();
        assert!(prepare_worktree_target(&repo, "topic", &parent).is_err());
        std::fs::set_permissions(&parent, original).unwrap();
        assert_eq!(discover_worktrees(&repo).unwrap().len(), 1);
    }

    #[test]
    fn resolving_worktree_target_is_read_only_even_with_missing_parent() {
        let root = TempDir::new().unwrap();
        let repo = init_temp_repo(root.path(), "sample");
        let parent = root.path().join("my trees");
        let target = prepare_worktree_target(&repo, "topic/a", &parent).unwrap();
        assert_eq!(
            target.path,
            canonicalize_path(root.path()).join("my trees/sample/topic-a")
        );
        assert!(!parent.exists());
        let created = create_worktree(&repo, "topic/a", true, &parent).unwrap();
        assert_eq!(created.path, target.path);
        assert!(prepare_worktree_target(&repo, "topic-a", &parent).is_err());
    }

    #[test]
    fn hidden_untracked_files_prevent_removal() {
        let root = TempDir::new().unwrap();
        let repo = init_temp_repo(root.path(), "repo");
        run_git_test(&repo, &["config", "status.showUntrackedFiles", "no"]);
        let path = create_worktree(&repo, "topic", true, &root.path().join("worktrees"))
            .unwrap()
            .path;
        let file = path.join("untracked");
        std::fs::write(&file, "keep this").unwrap();
        assert!(git_workspace_status(&path).unwrap().dirty);
        assert!(matches!(
            remove_worktree(&path, false),
            Err(WorktreeError::DirtyWorktree(_))
        ));
        assert_eq!(std::fs::read_to_string(file).unwrap(), "keep this");
    }

    #[test]
    fn hidden_index_changes_survive_rollback_and_forced_removal() {
        for flag in ["--assume-unchanged", "--skip-worktree"] {
            let root = TempDir::new().unwrap();
            let repo = init_temp_repo(root.path(), "repo");
            let created = create_worktree_for_registration(
                &repo,
                "topic",
                true,
                &root.path().join("worktrees"),
            )
            .unwrap();
            let path = created.info.path.clone();
            run_git_test(&path, &["update-index", flag, "README.md"]);
            let file = path.join("README.md");
            std::fs::write(&file, "keep this").unwrap();
            assert!(created.rollback().unwrap_err().contains("README.md"));
            assert!(remove_worktree(&path, false).is_err());
            std::fs::write(path.join("visible"), "confirmed").unwrap();
            assert!(remove_worktree(&path, true).is_err());
            assert_eq!(std::fs::read_to_string(file).unwrap(), "keep this");
        }
    }

    #[test]
    fn removal_allows_absent_sparse_entries_and_ignored_files() {
        let root = TempDir::new().unwrap();
        let repo = init_temp_repo(root.path(), "repo");
        std::fs::write(repo.join(".git/info/exclude"), "cache\n").unwrap();
        let path = create_worktree(&repo, "topic", true, &root.path().join("worktrees"))
            .unwrap()
            .path;
        run_git_test(&path, &["update-index", "--skip-worktree", "README.md"]);
        std::fs::remove_file(path.join("README.md")).unwrap();
        std::fs::write(path.join("cache"), "ignored").unwrap();
        remove_worktree(&path, false).unwrap();
    }

    #[test]
    fn failed_status_probe_does_not_report_clean() {
        let root = TempDir::new().unwrap();
        let repo = init_temp_repo(root.path(), "repo");
        std::fs::write(repo.join(".git/index"), "corrupt").unwrap();
        assert!(observation::git_worktree_is_dirty(&repo).is_err());
    }

    #[test]
    fn worktree_rollback_preserves_ignored_files_and_new_commits() {
        let root = TempDir::new().unwrap();
        let base = root.path().join("worktrees");
        let repo = init_temp_repo(root.path(), "repo");
        std::fs::write(repo.join(".git/info/exclude"), "local-cache\n").unwrap();

        let ignored = create_worktree_for_registration(&repo, "ignored", true, &base).unwrap();
        let file = ignored.info.path.join("local-cache");
        std::fs::write(&file, "keep this").unwrap();
        assert!(ignored.rollback().unwrap_err().contains("local files"));
        assert_eq!(std::fs::read_to_string(file).unwrap(), "keep this");

        let advanced = create_worktree_for_registration(&repo, "advanced", true, &base).unwrap();
        let path = advanced.info.path.clone();
        run_git_test(
            &path,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.com",
                "commit",
                "--allow-empty",
                "-m",
                "new work",
            ],
        );
        assert!(
            advanced
                .rollback()
                .unwrap_err()
                .contains("no longer matches")
        );
        assert_eq!(current_branch(&path).as_deref(), Some("advanced"));
    }

    #[cfg(unix)]
    #[test]
    fn worktree_creation_reports_checkout_left_by_failed_hook() {
        use std::os::unix::fs::PermissionsExt;

        let root = TempDir::new().unwrap();
        let repo = init_temp_repo(root.path(), "repo");
        let hooks = root.path().join("hooks");
        std::fs::create_dir(&hooks).unwrap();
        run_git_test(
            &repo,
            &["config", "core.hooksPath", hooks.to_str().unwrap()],
        );
        let hook = hooks.join("post-checkout");
        std::fs::write(
            &hook,
            "#!/bin/sh\necho keep > hook-output\necho checkout-hook-failed >&2\nexit 7\n",
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

        let base = root.path().join("worktrees");
        let target = base.join("repo").join("failing-hook");
        let error = create_worktree(&repo, "failing-hook", true, &base).unwrap_err();
        assert_eq!(
            std::fs::read_to_string(target.join("hook-output")).unwrap(),
            "keep\n"
        );
        assert_eq!(current_branch(&target).as_deref(), Some("failing-hook"));
        assert!(error.contains("checkout-hook-failed"), "{error}");
        assert!(error.contains(target.to_str().unwrap()), "{error}");
        assert!(error.contains("git worktree list"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn worktree_rollback_preserves_commits_made_by_checkout_hooks() {
        use std::os::unix::fs::PermissionsExt;

        let root = TempDir::new().unwrap();
        let repo = init_temp_repo(root.path(), "repo");
        let hook = repo.join(".git/hooks/post-checkout");
        std::fs::write(
            &hook,
            "#!/bin/sh\ngit -c user.name=Fixture -c user.email=fixture@example.com commit --allow-empty -m hook\n",
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

        let created =
            create_worktree_for_registration(&repo, "hook", true, &root.path().join("worktrees"))
                .unwrap();
        let path = created.info.path.clone();
        assert!(
            created
                .rollback()
                .unwrap_err()
                .contains("no longer matches")
        );
        assert_eq!(current_branch(&path).as_deref(), Some("hook"));
    }

    #[test]
    fn creates_chained_worktree_under_primary_repo_name() {
        let root = TempDir::new().unwrap();
        let base_dir = TempDir::new().unwrap();
        let repo = init_temp_repo(root.path(), "primary-repo");

        let wt1 = create_worktree(&repo, "feat/one", true, base_dir.path()).unwrap();
        assert_eq!(
            std::fs::canonicalize(&wt1.path).unwrap(),
            std::fs::canonicalize(base_dir.path().join("primary-repo").join("feat-one")).unwrap()
        );

        let wt2 = create_worktree(&wt1.path, "feat/two", true, base_dir.path()).unwrap();
        assert_eq!(
            std::fs::canonicalize(&wt2.path).unwrap(),
            std::fs::canonicalize(base_dir.path().join("primary-repo").join("feat-two")).unwrap()
        );
        assert!(!base_dir.path().join("feat-one").join("feat-two").exists());
    }

    #[cfg(unix)]
    #[test]
    fn dirty_removal_preflight_needs_only_one_successful_worktree_listing() {
        use std::os::unix::fs::PermissionsExt;

        const CHECKOUT: &str = "DAEDALUS_TEST_DIRTY_PREFLIGHT_CHECKOUT";
        if let Some(checkout) = std::env::var_os(CHECKOUT) {
            let checkout = PathBuf::from(checkout);
            assert!(
                matches!(
                    validate_worktree_removal(&checkout, false),
                    Err(WorktreeError::DirtyWorktree(path)) if path == checkout
                ),
                "dirty removal preflight must reject an already classified linked checkout"
            );
            assert!(
                probe_git_status_and_branch(&checkout)
                    .unwrap_err()
                    .contains("injected error on repeated worktree list")
            );
            return;
        }

        let temp = TempDir::new().unwrap();
        let repo = init_temp_repo(temp.path(), "repo");
        let checkout = create_worktree(&repo, "dirty", true, &temp.path().join("worktrees"))
            .unwrap()
            .path;
        std::fs::write(checkout.join("README.md"), "# dirty\n").unwrap();
        let bin = temp.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let wrapper = bin.join("git");
        std::fs::write(
            &wrapper,
            r#"#!/bin/sh
if [ "$3" = worktree ] && [ "$4" = list ]; then
    if [ -e "$DAEDALUS_TEST_GIT_LIST_MARKER" ]; then
        printf 'injected error on repeated worktree list
' >&2
        exit 1
    fi
    : > "$DAEDALUS_TEST_GIT_LIST_MARKER"
fi
exec "$DAEDALUS_TEST_REAL_GIT" "$@"
"#,
        )
        .unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();

        let path = std::env::var_os("PATH").unwrap();
        let real_git = std::env::split_paths(&path)
            .map(|entry| entry.join("git"))
            .find(|candidate| candidate.is_file())
            .unwrap()
            .canonicalize()
            .unwrap();
        let path =
            std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path))).unwrap();
        // Keep the Git wrapper and its counter local to a subprocess test.
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "worktree::tests::dirty_removal_preflight_needs_only_one_successful_worktree_listing",
            ])
            .env("PATH", path)
            .env("DAEDALUS_TEST_REAL_GIT", real_git)
            .env("DAEDALUS_TEST_GIT_LIST_MARKER", temp.path().join("first-list"))
            .env(CHECKOUT, checkout)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(temp.path().join("first-list").exists());
    }

    #[test]
    fn git_workspace_status_and_remove_worktree_lifecycle() {
        let root = TempDir::new().unwrap();
        let base_dir = TempDir::new().unwrap();
        let non_git = TempDir::new().unwrap();

        assert_eq!(git_workspace_status(non_git.path()), None);
        assert!(matches!(
            remove_worktree(non_git.path(), false),
            Err(WorktreeError::NotAWorktree(_))
        ));

        let repo = init_temp_repo(root.path(), "app");
        let primary_status = git_workspace_status(&repo).unwrap();
        assert!(!primary_status.is_worktree);
        assert!(!primary_status.dirty);

        // Must refuse to remove primary repo checkout even with force = true
        assert!(matches!(
            remove_worktree(&repo, false),
            Err(WorktreeError::PrimaryCheckout(_))
        ));
        assert!(matches!(
            remove_worktree(&repo, true),
            Err(WorktreeError::PrimaryCheckout(_))
        ));

        let wt_clean = create_worktree(&repo, "feat/clean", true, base_dir.path()).unwrap();
        let clean_status = git_workspace_status(&wt_clean.path).unwrap();
        assert!(clean_status.is_worktree);
        assert!(!clean_status.dirty);

        // Clean worktree removes cleanly without force
        remove_worktree(&wt_clean.path, false).unwrap();
        assert!(!wt_clean.path.exists());

        // Dirty worktree fails without force, succeeds with force
        let wt_dirty = create_worktree(&repo, "feat/dirty", true, base_dir.path()).unwrap();
        std::fs::write(wt_dirty.path.join("README.md"), "# modified\n").unwrap();
        std::fs::write(wt_dirty.path.join("untracked.txt"), "hi\n").unwrap();
        let dirty_status = git_workspace_status(&wt_dirty.path).unwrap();
        assert!(dirty_status.is_worktree);
        assert!(dirty_status.dirty);

        assert!(matches!(
            remove_worktree(&wt_dirty.path, false),
            Err(WorktreeError::DirtyWorktree(_))
        ));
        assert!(wt_dirty.path.exists());

        remove_worktree(&wt_dirty.path, true).unwrap();
        assert!(!wt_dirty.path.exists());
    }
}
