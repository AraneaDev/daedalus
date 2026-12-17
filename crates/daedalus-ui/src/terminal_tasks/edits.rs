use super::Selection;
use daedalus_proto::{
    PaneId,
    actions_v2::{TerminalTask, TerminalTasks},
    task_tree::{Axis, SplitNode, Trees, from_flat},
};
use daedalus_ui::bridge::TaskSelection;
use uuid::Uuid;

pub(super) enum TaskEdit {
    Create(String),
    Name(PaneId, String),
    Nest(PaneId, PaneId, Axis),
    Flatten,
    Split(SplitEdit),
    Move(PaneId, Option<Uuid>),
    Restore(PaneId, Option<Uuid>),
    Park(PaneId),
}

pub(super) enum SplitEdit {
    Rename(String),
    Ratio(u16),
    Orientation(bool),
    Swap(PaneId, PaneId),
}

pub(super) fn nest_task_pane(
    tab: &mut TerminalTask,
    map: &mut Trees,
    focus: PaneId,
    other: PaneId,
    axis: Axis,
) -> Selection {
    let key = tab.id.to_string();
    if !tab.panes.contains(&other) || focus == other {
        return None;
    }
    let mut tree = map
        .get(&key)
        .cloned()
        .or_else(|| from_flat(tab))
        .and_then(|tree| tree.map_leaves(&|id| (id != other).then_some(id)))?;
    if !tree.split_after(focus, other, axis) {
        return None;
    }
    tree.project(tab);
    map.insert(key, tree);
    Some(TaskSelection::RevealSplit {
        task: tab.id,
        focus: Some(focus),
        other: Some(other),
    })
}

pub(super) fn edit_task_split(
    tab: &mut TerminalTask,
    mut tree: Option<&mut SplitNode>,
    edit: SplitEdit,
    focus: Option<PaneId>,
    select: &mut Selection,
) -> bool {
    match edit {
        SplitEdit::Rename(name) => tab.name = name,
        SplitEdit::Ratio(ratio) => tab.ratio = ratio,
        SplitEdit::Orientation(vertical) => {
            tab.vertical = vertical;
            *select = Some(TaskSelection::RevealSplit {
                task: tab.id,
                focus,
                other: None,
            });
        }
        SplitEdit::Swap(a, b) => {
            if !swap(tab, tree.as_deref_mut(), a, b) {
                return false;
            }
        }
    }
    if let Some(SplitNode::Split { axis, ratio, .. }) = tree {
        *axis = if tab.vertical {
            Axis::Vertical
        } else {
            Axis::Horizontal
        };
        *ratio = tab.ratio;
    }
    true
}

pub(super) fn move_task_pane(
    tasks: &mut TerminalTasks,
    trees: &mut Option<Trees>,
    id: PaneId,
    target: Option<Uuid>,
) {
    for tab in &mut tasks.tabs {
        if Some(tab.id) == target {
            append_pane(tab, id, trees);
        } else if tab.panes.contains(&id) {
            tab.panes.retain(|p| *p != id);
            let key = tab.id.to_string();
            if let Some(map) = trees.as_mut()
                && let Some(tree) = map.remove(&key)
                && let Some(tree) = tree.map_leaves(&|p| (p != id).then_some(p))
            {
                tree.project(tab);
                if matches!(tree, SplitNode::Split { .. }) {
                    map.insert(key, tree);
                }
            }
        }
    }
}

pub(super) fn append_pane(tab: &mut TerminalTask, id: PaneId, trees: &mut Option<Trees>) {
    let key = tab.id.to_string();
    if let Some(map) = trees.as_mut()
        && let Some(root) = map.remove(&key)
    {
        let tree = SplitNode::Split {
            axis: Axis::Horizontal,
            ratio: 50,
            first: Box::new(root),
            second: Box::new(SplitNode::Leaf(id)),
        };
        tree.project(tab);
        map.insert(key, tree);
    } else {
        tab.panes.push(id);
    }
}

pub(super) fn swap(
    tab: &mut TerminalTask,
    tree: Option<&mut SplitNode>,
    a: PaneId,
    b: PaneId,
) -> bool {
    let index = |id| tab.panes.iter().position(|p| *p == id);
    let (Some(i), Some(j)) = (index(a), index(b)) else {
        return false;
    };
    tab.panes.swap(i, j);
    if let Some(t) = tree {
        *t = t
            .map_leaves(&|id| {
                Some(if id == a {
                    b
                } else if id == b {
                    a
                } else {
                    id
                })
            })
            .expect("swap preserves leaves");
    }
    true
}
