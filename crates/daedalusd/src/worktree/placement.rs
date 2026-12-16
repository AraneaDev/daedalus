use super::{
    CreatedWorktree, WorktreeTarget, create_prepared, discover_worktrees, prepare_destination,
    run_git_with_timeout,
};
use daedalus_proto::{WorktreeTarget as Request, WorktreeTargetPreview, actions_v2::BranchIntent};
use std::ffi::OsStr;
use std::path::Path;

fn resolve(
    repo: &Path,
    branch: &str,
    parent: &Path,
    request: &Request,
) -> Result<(WorktreeTarget, String), String> {
    if request.parent.is_some() && request.path.is_some() {
        return Err("Choose an exact path or a parent folder, not both.".into());
    }
    if request.intent == BranchIntent::Existing && request.base.is_some() {
        return Err("An existing branch already has a starting commit. Remove the base.".into());
    }
    let target = prepare_destination(repo, branch, parent, request.path.as_deref())?;
    let git = |args: &[&str]| {
        run_git_with_timeout(
            &target.repo_root,
            &args.iter().map(OsStr::new).collect::<Vec<_>>(),
        )
    };
    let reference = format!("refs/heads/{branch}");
    if branch == "HEAD" || !git(&["check-ref-format", &reference])?.status.success() {
        return Err(format!("Invalid branch name '{branch}'."));
    }
    let exists = git(&["show-ref", "--verify", "--quiet", &reference])?;
    if !matches!(exists.status.code(), Some(0 | 1)) {
        return Err(format!(
            "Cannot inspect branch '{branch}': {}",
            exists.stderr.trim()
        ));
    }
    let base = match request.intent {
        BranchIntent::Create => {
            if exists.status.success() {
                return Err(format!(
                    "Branch '{branch}' already exists. Choose the existing branch."
                ));
            }
            request.base.as_deref().unwrap_or("HEAD")
        }
        BranchIntent::Existing => {
            if !exists.status.success() {
                return Err(format!("Local branch '{branch}' does not exist."));
            }
            if discover_worktrees(&target.repo_root)?
                .iter()
                .any(|wt| wt.branch.as_deref() == Some(branch))
            {
                return Err(format!("Branch '{branch}' is already checked out."));
            }
            reference.as_str()
        }
    };
    if base.trim().is_empty() || base.starts_with('-') || base.chars().any(char::is_control) {
        return Err("Enter a valid base revision.".into());
    }
    let output = git(&[
        "rev-parse",
        "--verify",
        "--end-of-options",
        &format!("{base}^{{commit}}"),
    ])?;
    let oid = output.stdout.trim();
    if !output.status.success()
        || !matches!(oid.len(), 40 | 64)
        || !oid.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(format!("Cannot resolve '{base}' to a commit."));
    }
    Ok((target, oid.to_owned()))
}

pub(crate) fn preview_target(
    repo: &Path,
    branch: &str,
    parent: &Path,
    request: &Request,
) -> Result<WorktreeTargetPreview, String> {
    let (target, commit) = resolve(repo, branch, parent, request)?;
    Ok(WorktreeTargetPreview {
        source_root: target.repo_root,
        path: target.path,
        commit,
    })
}

pub(crate) fn create_reviewed(
    repo: &Path,
    branch: &str,
    parent: &Path,
    request: &Request,
    preview: &WorktreeTargetPreview,
) -> Result<CreatedWorktree, String> {
    let (target, commit) = resolve(repo, branch, parent, request)?;
    if preview.source_root != target.repo_root {
        return Err("Source checkout changed. Review the worktree again.".into());
    }
    if preview.path != target.path || preview.commit != commit {
        return Err(
            "Worktree location or starting commit changed. Review the destination again.".into(),
        );
    }
    let created = create_prepared(
        target,
        branch,
        request.intent == BranchIntent::Create,
        Some(&commit),
    )?;
    // A hook or concurrent Git operation may have changed the checkout. Preserve its files.
    if created.info.head != commit
        || created.info.branch.as_deref() != Some(branch)
        || created.canonical_target != preview.path
    {
        return Err(format!(
            "Checkout changed during creation. Inspect {} with git worktree list before retrying.",
            created.info.path.display()
        ));
    }
    Ok(created)
}
