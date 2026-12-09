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

/// The full repository order after moving `active` one group up or down, or `None` when it
/// cannot move. Folders outside a repository have no position to move.
pub(crate) fn moved_project_order(
    groups: &[Option<&Path>],
    active: Option<&Path>,
    up: bool,
) -> Option<Vec<std::path::PathBuf>> {
    let active = active?;
    let mut order: Vec<&Path> = groups.iter().flatten().copied().collect();
    let index = order.iter().position(|repo| *repo == active)?;
    let neighbour = if up {
        index.checked_sub(1)?
    } else {
        Some(index + 1).filter(|next| *next < order.len())?
    };
    order.swap(index, neighbour);
    Some(order.into_iter().map(Path::to_path_buf).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn moving_a_project_swaps_it_with_its_neighbour_and_pins_every_repository() {
        let groups = [
            Some(Path::new("/a")),
            Some(Path::new("/b")),
            Some(Path::new("/c")),
            None,
        ];
        assert_eq!(
            moved_project_order(&groups, Some(Path::new("/b")), true),
            Some(paths(&["/b", "/a", "/c"]))
        );
        assert_eq!(
            moved_project_order(&groups, Some(Path::new("/b")), false),
            Some(paths(&["/a", "/c", "/b"]))
        );
    }

    #[test]
    fn a_project_at_the_edge_or_outside_a_repository_does_not_move() {
        let groups = [Some(Path::new("/a")), Some(Path::new("/b")), None];
        assert_eq!(
            moved_project_order(&groups, Some(Path::new("/a")), true),
            None
        );
        assert_eq!(
            moved_project_order(&groups, Some(Path::new("/b")), false),
            None
        );
        assert_eq!(moved_project_order(&groups, None, true), None);
        assert_eq!(moved_project_order(&groups, None, false), None);
        assert_eq!(
            moved_project_order(&[Some(Path::new("/a"))], Some(Path::new("/a")), false),
            None
        );
    }
}
