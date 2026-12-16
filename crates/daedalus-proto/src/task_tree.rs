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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PaneDestination {
    Split {
        workspace_id: crate::WorkspaceId,
        revision: u64,
        neighbor: PaneId,
        direction: Direction,
        /// Percentage taken by the left or top child.
        ratio: u16,
    },
    NewTab {
        workspace_id: crate::WorkspaceId,
        revision: u64,
        name: String,
    },
    NewWorkspace {
        name: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// All leaves tile the unit square, so the closest candidates share the
/// requested edge. Exact hundredths at every depth preserve traversal ties.
pub fn neighbor(tree: &SplitNode, pane: PaneId, direction: Direction) -> Option<PaneId> {
    const UNIT: u128 = 100u128.pow(MAX_DEPTH as u32);
    type Bounds = [u128; 4];
    fn visit(node: &SplitNode, bounds: Bounds, out: &mut Vec<(PaneId, Bounds)>) {
        match node {
            SplitNode::Leaf(id) => out.push((*id, bounds)),
            SplitNode::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let i = usize::from(*axis == Axis::Vertical);
                let mut a = bounds;
                let mut b = bounds;
                let cut = bounds[i] + (bounds[i + 2] - bounds[i]) / 100 * u128::from(*ratio);
                a[i + 2] = cut;
                b[i] = cut;
                visit(first, a, out);
                visit(second, b, out);
            }
        }
    }
    let mut leaves = Vec::new();
    visit(tree, [0, 0, UNIT, UNIT], &mut leaves);
    let source = leaves.iter().find(|(id, _)| *id == pane)?.1;
    let (near, far, across) = match direction {
        Direction::Left => (0, 2, 1),
        Direction::Right => (2, 0, 1),
        Direction::Up => (1, 3, 0),
        Direction::Down => (3, 1, 0),
    };
    let mut best = None;
    let mut longest = 0;
    for (id, bounds) in leaves {
        if bounds[far] != source[near] {
            continue;
        }
        let overlap = bounds[across + 2]
            .min(source[across + 2])
            .saturating_sub(bounds[across].max(source[across]));
        if overlap > longest {
            longest = overlap;
            best = Some(id);
        }
    }
    best
}

impl SplitNode {
    /// Follow the original tree, including branches hidden by this viewer.
    /// Each false step selects the first child, each true step the second.
    pub fn resize(&mut self, path: &[bool], percent: i32) -> bool {
        let Self::Split {
            ratio,
            first,
            second,
            ..
        } = self
        else {
            return false;
        };
        if let Some((&right, tail)) = path.split_first() {
            return if right { second } else { first }.resize(tail, percent);
        }
        *ratio = percent.clamp(15, 85) as u16;
        true
    }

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
        let direction = match axis {
            Axis::Horizontal => Direction::Right,
            Axis::Vertical => Direction::Down,
        };
        self.split_at(focus, added, direction, 50)
    }

    pub fn split_at(
        &mut self,
        focus: PaneId,
        added: PaneId,
        direction: Direction,
        ratio: u16,
    ) -> bool {
        if focus == added || !(15..=85).contains(&ratio) {
            return false;
        }
        match self {
            Self::Leaf(id) if *id == focus => {
                let (axis, a, b) = match direction {
                    Direction::Left => (Axis::Horizontal, added, focus),
                    Direction::Right => (Axis::Horizontal, focus, added),
                    Direction::Up => (Axis::Vertical, added, focus),
                    Direction::Down => (Axis::Vertical, focus, added),
                };
                *self = Self::Split {
                    axis,
                    ratio,
                    first: Box::new(Self::Leaf(a)),
                    second: Box::new(Self::Leaf(b)),
                };
                true
            }
            Self::Leaf(_) => false,
            Self::Split { first, second, .. } => {
                first.split_at(focus, added, direction, ratio)
                    || second.split_at(focus, added, direction, ratio)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn move_live_target_direction_and_first_child_ratio() {
        let a = PaneId::new();
        let b = PaneId::new();
        for (dir, axis, first, second) in [
            (Direction::Left, Axis::Horizontal, b, a),
            (Direction::Right, Axis::Horizontal, a, b),
            (Direction::Up, Axis::Vertical, b, a),
            (Direction::Down, Axis::Vertical, a, b),
        ] {
            let mut tree = SplitNode::Leaf(a);
            assert!(!tree.split_at(a, b, dir, 14));
            assert!(!tree.split_at(a, b, dir, 86));
            assert!(tree.split_at(a, b, dir, 15));
            assert_eq!(
                tree,
                SplitNode::Split {
                    axis,
                    ratio: 15,
                    first: Box::new(SplitNode::Leaf(first)),
                    second: Box::new(SplitNode::Leaf(second)),
                }
            );
        }
    }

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

    #[test]
    fn phase_10_neighbor_unequal_edges() {
        let tab = fixture();
        let [a, b, c] = tab.panes[..] else {
            unreachable!()
        };
        let mut tree = SplitNode::Leaf(a);
        tree.split_after(a, b, Axis::Horizontal);
        tree.split_after(b, c, Axis::Vertical);
        assert_eq!(neighbor(&tree, a, Direction::Right), Some(b));
        tree.resize(&[true], 30);
        assert_eq!(neighbor(&tree, a, Direction::Right), Some(c));
        assert_eq!(neighbor(&tree, c, Direction::Right), None);
        assert_eq!(neighbor(&tree, c, Direction::Up), Some(b));
        assert_eq!(neighbor(&tree, b, Direction::Left), Some(a));
        assert_eq!(neighbor(&tree, b, Direction::Down), Some(c));
    }

    #[test]
    fn phase_10_drag_bounded_ratio() {
        let tab = fixture();
        let mut tree = from_flat(&tab).unwrap();
        tree.split_after(tab.panes[0], PaneId::new(), Axis::Horizontal);
        for (requested, expected) in [(-50, 15), (200, 85)] {
            assert!(tree.resize(&[true], requested));
            let SplitNode::Split {
                ratio,
                first,
                second,
                ..
            } = &tree
            else {
                unreachable!()
            };
            assert_eq!(*ratio, 37);
            assert!(matches!(**first, SplitNode::Split { ratio: 50, .. }));
            assert!(matches!(**second,SplitNode::Split {ratio,..} if ratio==expected));
        }
        assert!(!tree.resize(&[true, true], 40));
    }
}
