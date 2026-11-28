use super::{SourceFields, run};
use daedalus_proto::WorkspaceInfo;
use daedalus_proto::workbench::{CommandOutput, WorkspaceCommand};

const OUTPUT: &str = "detail.Output";

pub(crate) async fn git_diff(workspace: &WorkspaceInfo) -> SourceFields {
    let mut status = git(
        workspace,
        &["status", "--porcelain=v1", "--untracked-files=normal"],
    )
    .await;
    if status.get("level").is_none_or(|level| level != "ok") {
        return status;
    }
    let Some(changes) = status.remove(OUTPUT) else {
        let label = "Working tree is clean";
        status.insert("label".into(), label.into());
        status.insert("detail.Git status".into(), label.into());
        return status;
    };

    let untracked = changes
        .lines()
        .filter_map(|line| line.strip_prefix("?? "))
        .collect::<Vec<_>>()
        .join("\n");
    let has_tracked_changes = changes.lines().any(|line| !line.starts_with("?? "));
    let mut fields = if has_tracked_changes {
        let mut diff = git_patch(workspace, Some("HEAD")).await;
        if diff.get("exit_code").is_some_and(|code| code == "128")
            && has_unborn_head(workspace).await
        {
            diff = initial_diff(workspace).await;
        }
        if !diff.contains_key(OUTPUT) {
            if diff.get("level").is_some_and(|level| level == "ok") {
                diff.insert("label".into(), "Git worktree changes".into());
            }
            diff.insert("detail.Git status".into(), changes);
        }
        diff
    } else {
        status.insert("label".into(), "Untracked files".into());
        status
    };
    if !untracked.is_empty() {
        fields.insert("detail.Untracked files".into(), untracked);
    }
    fields
}

async fn has_unborn_head(workspace: &WorkspaceInfo) -> bool {
    // Ask for branch headers without including path records in the bounded output.
    let status = git(
        workspace,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "--untracked-files=no",
            "--",
            ":(top,glob,exclude)**",
        ],
    )
    .await;
    status.get("level").is_some_and(|level| level == "ok")
        && status
            .get(OUTPUT)
            .is_some_and(|text| text.lines().any(|line| line == "# branch.oid (initial)"))
}

async fn initial_diff(workspace: &WorkspaceInfo) -> SourceFields {
    let mut staged = git_patch(workspace, Some("--cached")).await;
    if staged.get("level").is_none_or(|level| level != "ok") {
        return staged;
    }
    let mut unstaged = git_patch(workspace, None).await;
    if unstaged.get("level").is_none_or(|level| level != "ok") {
        if let Some(patch) = staged.remove(OUTPUT) {
            unstaged.insert("detail.Staged diff".into(), patch);
        }
        return unstaged;
    }
    if !staged.contains_key(OUTPUT) {
        return unstaged;
    }
    if let Some(patch) = unstaged.remove(OUTPUT) {
        staged.insert("detail.Unstaged diff".into(), patch);
    }
    staged
}

async fn git_patch(workspace: &WorkspaceInfo, comparison: Option<&str>) -> SourceFields {
    let mut args = vec!["diff", "--no-ext-diff", "--no-textconv", "--no-color"];
    args.extend(comparison);
    args.push("--");
    git(workspace, &args).await
}

async fn git(workspace: &WorkspaceInfo, args: &[&str]) -> SourceFields {
    let spec = WorkspaceCommand {
        argv: ["git", "--no-pager"]
            .into_iter()
            .chain(args.iter().copied())
            .map(str::to_owned)
            .collect(),
        env: Vec::new(),
        timeout_seconds: None,
    };
    run(workspace, &spec, &CommandOutput::Text { contains: None }).await
}
