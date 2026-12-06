//! Workspace naming and grouping helpers shared by `state` and the sidebar. A leaf module:
//! it imports nothing from the rest of daedalus-ui.

use daedalus_proto::PaneId;
use std::collections::HashMap;
use std::path::Path;

type WorkspaceView = daedalus_proto::types::Workspace<PaneId>;

pub(crate) fn workspace_namesakes<'a>(
    workspace: &'a WorkspaceView,
    workspaces: &'a [WorkspaceView],
) -> impl Iterator<Item = &'a WorkspaceView> + Clone {
    workspaces
        .iter()
        .filter(|other| other.id != workspace.id && other.name == workspace.name)
}

pub fn workspace_display_label(workspace: &WorkspaceView, workspaces: &[WorkspaceView]) -> String {
    let mut namesakes = workspace_namesakes(workspace, workspaces).peekable();
    if namesakes.peek().is_none() {
        return workspace.name.clone();
    }
    let mut label = format!("{} · {}", workspace.name, workspace.root_dir.display());
    if namesakes.any(|other| other.root_dir == workspace.root_dir) {
        label.push_str(&format!(" · {}", workspace.id));
    }
    label
}

/// First-seen repository order, with daemon order preserved inside each group.
pub(crate) fn repository_groups(workspaces: &[WorkspaceView]) -> Vec<(Option<&Path>, Vec<usize>)> {
    let mut groups: Vec<(Option<&Path>, Vec<usize>)> = Vec::new();
    let mut by_repo: HashMap<Option<&Path>, usize> = HashMap::new();
    for (i, ws) in workspaces.iter().enumerate() {
        let repo = ws.project.repository.as_deref();
        if let Some(group) = by_repo.get(&repo) {
            groups[*group].1.push(i);
        } else {
            by_repo.insert(repo, groups.len());
            groups.push((repo, vec![i]));
        }
    }
    groups
}
