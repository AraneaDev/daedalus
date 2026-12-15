//! Optional shared geometry. A missing tree keeps the original flat renderer.
use crate::{
    PaneId,
    actions_v2::{TerminalTask, TerminalTasks},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

pub type Trees = BTreeMap<String, SplitNode>;
pub const MAX_DEPTH: usize = 16;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskLayout {
    pub tasks: TerminalTasks,
    pub trees: Trees,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum SplitNode {
    Leaf(PaneId),
    Split {
        axis: Axis,
        ratio: u16,
        first: Box<Self>,
        second: Box<Self>,
    },
}

/// Materialize only on explicit edits. Balance the tail so equal shares
/// remain representable within the per-split ratio bounds.
pub fn from_flat(task: &TerminalTask) -> Option<SplitNode> {
    fn build(ids: &[PaneId], axis: Axis, leading: Option<u16>) -> SplitNode {
        if ids.len() == 1 {
            return SplitNode::Leaf(ids[0]);
        }
        let mid = if leading.is_some() {
            1
        } else {
            ids.len().div_ceil(2)
        };
        SplitNode::Split {
            axis,
            ratio: leading.unwrap_or_else(|| ((100 * mid + ids.len() / 2) / ids.len()) as u16),
            first: Box::new(build(&ids[..mid], axis, None)),
            second: Box::new(build(&ids[mid..], axis, None)),
        }
    }
    let axis = if task.vertical {
        Axis::Vertical
    } else {
        Axis::Horizontal
    };
    (!task.panes.is_empty()).then(|| build(&task.panes, axis, Some(task.ratio)))
}

impl SplitNode {
    pub fn project(&self, task: &mut TerminalTask) {
        fn visit(node: &SplitNode, ids: &mut Vec<PaneId>) {
            match node {
                SplitNode::Leaf(id) => ids.push(*id),
                SplitNode::Split { first, second, .. } => {
                    visit(first, ids);
                    visit(second, ids);
                }
            }
        }
        task.panes.clear();
        visit(self, &mut task.panes);
        if let Self::Split { axis, ratio, .. } = self {
            task.vertical = *axis == Axis::Vertical;
            task.ratio = *ratio;
        }
    }

    pub fn matches(&self, task: &TerminalTask) -> bool {
        fn valid(node: &SplitNode, depth: usize, seen: &mut HashSet<PaneId>) -> bool {
            match node {
                SplitNode::Leaf(id) => seen.insert(*id),
                SplitNode::Split {
                    first,
                    second,
                    ratio,
                    ..
                } => {
                    depth < MAX_DEPTH
                        && (15..=85).contains(ratio)
                        && valid(first, depth + 1, seen)
                        && valid(second, depth + 1, seen)
                }
            }
        }
        if !valid(self, 0, &mut HashSet::new()) {
            return false;
        }
        let mut projected = task.clone();
        self.project(&mut projected);
        projected == *task
    }

    /// Keep surviving branches and promote the sibling of a removed pane.
    pub fn map_leaves(&self, edit: &impl Fn(PaneId) -> Option<PaneId>) -> Option<Self> {
        match self {
            Self::Leaf(id) => edit(*id).map(Self::Leaf),
            Self::Split {
                axis,
                ratio,
                first,
                second,
            } => match (first.map_leaves(edit), second.map_leaves(edit)) {
                (Some(a), Some(b)) => Some(Self::Split {
                    axis: *axis,
                    ratio: *ratio,
                    first: Box::new(a),
                    second: Box::new(b),
                }),
                (a, b) => a.or(b),
            },
        }
    }

    pub fn split_after(&mut self, focus: PaneId, added: PaneId, axis: Axis) -> bool {
        match self {
            Self::Leaf(id) if *id == focus => {
                *self = Self::Split {
                    axis,
                    ratio: 50,
                    first: Box::new(Self::Leaf(focus)),
                    second: Box::new(Self::Leaf(added)),
                };
                true
            }
            Self::Leaf(_) => false,
            Self::Split { first, second, .. } => {
                first.split_after(focus, added, axis) || second.split_after(focus, added, axis)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn fixture() -> TerminalTask {
        TerminalTask {
            id: Uuid::new_v4(),
            name: "Build".into(),
            panes: (0..3).map(|_| PaneId(Uuid::new_v4())).collect(),
            vertical: true,
            ratio: 37,
        }
    }

    #[test]
    fn phase_09_tree_flat_round_trip() {
        let original = fixture();
        let tree = from_flat(&original).unwrap();
        let mut projected = TerminalTask {
            panes: vec![],
            vertical: false,
            ratio: 50,
            ..original.clone()
        };
        tree.project(&mut projected);
        assert_eq!(projected, original);
        assert!(tree.matches(&original));
    }

    #[test]
    fn phase_09_tree_duplicate_leaf() {
        let mut tab = fixture();
        tab.panes[1] = tab.panes[0];
        assert!(!from_flat(&tab).unwrap().matches(&tab));
    }

    #[test]
    fn phase_09_tree_depth_and_inner_ratio() {
        let mut tab = fixture();
        let mut tree = SplitNode::Leaf(tab.panes[0]);
        for _ in 0..MAX_DEPTH {
            tree = SplitNode::Split {
                axis: Axis::Vertical,
                ratio: 15,
                first: Box::new(tree),
                second: Box::new(SplitNode::Leaf(PaneId::new())),
            };
        }
        tree.project(&mut tab);
        assert!(tree.matches(&tab));
        let mut deeper = tree.clone();
        assert!(deeper.split_after(tab.panes[0], PaneId::new(), Axis::Horizontal));
        deeper.project(&mut tab);
        assert!(!deeper.matches(&tab));
        tree.project(&mut tab);
        if let SplitNode::Split { first, .. } = &mut tree
            && let SplitNode::Split { ratio, .. } = first.as_mut()
        {
            *ratio = 86;
        }
        assert!(!tree.matches(&tab));
    }
}
