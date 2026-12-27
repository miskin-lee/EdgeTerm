//! Workspace pane layout tree, ported from `src/layout.ts`.
//!
//! A tree whose leaves are panes (each with its own tab strip) and whose
//! inner nodes split their space between children, side by side (`Row`) or
//! stacked (`Column`). Sizes are fractions of the parent that sum to 1, so the
//! tree carries no pixels and survives any window size. Trees are kept in
//! normal form: no split with a single child and no split nested inside a
//! split of the same direction.

/// Width of every draggable splitter, shared by pane and dock splitters.
pub const SPLITTER_PX: f32 = 5.0;
/// Smallest pane size along a split's axis while dragging its splitter.
pub const MIN_PANE_PX: f32 = 120.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitDir {
    Row,
    Column,
}

/// Where a new pane goes relative to an existing one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitSide {
    Left,
    Right,
    Up,
    Down,
}

impl SplitSide {
    pub fn direction(self) -> SplitDir {
        match self {
            SplitSide::Left | SplitSide::Right => SplitDir::Row,
            SplitSide::Up | SplitSide::Down => SplitDir::Column,
        }
    }

    pub fn is_before(self) -> bool {
        matches!(self, SplitSide::Left | SplitSide::Up)
    }
}

#[derive(Debug, Clone)]
pub enum LayoutNode {
    Leaf(String),
    Split {
        direction: SplitDir,
        children: Vec<LayoutNode>,
        /// One fraction per child, summing to 1 in normal form.
        sizes: Vec<f32>,
    },
}

impl LayoutNode {
    /// Pixel size of each pane for a given workspace size, subtracting
    /// `splitter` pixels between children at every split.
    pub fn pane_pixels(
        &self,
        workspace_w: f32,
        workspace_h: f32,
        splitter: f32,
    ) -> Vec<(String, f32, f32)> {
        let mut out = Vec::new();
        walk_pixels(self, workspace_w, workspace_h, splitter, &mut out);
        out
    }
}

fn walk_pixels(
    node: &LayoutNode,
    width: f32,
    height: f32,
    splitter: f32,
    out: &mut Vec<(String, f32, f32)>,
) {
    match node {
        LayoutNode::Leaf(id) => out.push((id.clone(), width.max(0.0), height.max(0.0))),
        LayoutNode::Split {
            direction,
            children,
            sizes,
        } => {
            let row = *direction == SplitDir::Row;
            let count = children.len();
            if count == 0 {
                return;
            }
            let total: f32 = if sizes.len() == children.len() && sizes.iter().sum::<f32>() > 0.0 {
                sizes.iter().sum()
            } else {
                count as f32
            };
            let gaps = splitter * count.saturating_sub(1) as f32;
            let available = if row {
                (width - gaps).max(0.0)
            } else {
                (height - gaps).max(0.0)
            };
            for (index, child) in children.iter().enumerate() {
                let weight = sizes.get(index).copied().unwrap_or(1.0) / total;
                let size = available * weight;
                if row {
                    walk_pixels(child, size, height, splitter, out);
                } else {
                    walk_pixels(child, width, size, splitter, out);
                }
            }
        }
    }
}

impl LayoutNode {
    pub fn leaf(id: &str) -> Self {
        LayoutNode::Leaf(id.to_string())
    }

    pub fn pane_ids(&self) -> Vec<String> {
        match self {
            LayoutNode::Leaf(id) => vec![id.clone()],
            LayoutNode::Split { children, .. } => {
                children.iter().flat_map(|child| child.pane_ids()).collect()
            }
        }
    }

    /// Puts a new pane beside an existing one, on the given side, taking half
    /// of its room. A pane already inside a split running that way becomes
    /// another child of that split instead of creating a nested row/column.
    pub fn split_pane(self, pane_id: &str, side: SplitSide, new_pane_id: &str) -> LayoutNode {
        let direction = side.direction();
        let before = side.is_before();
        self.split_pane_inner(pane_id, direction, before, new_pane_id)
            .normalize()
    }

    fn split_pane_inner(
        self,
        pane_id: &str,
        direction: SplitDir,
        before: bool,
        new_pane_id: &str,
    ) -> LayoutNode {
        match self {
            LayoutNode::Leaf(id) => {
                if id != pane_id {
                    return LayoutNode::Leaf(id);
                }
                let added = LayoutNode::leaf(new_pane_id);
                let (children, sizes) = if before {
                    (vec![added, LayoutNode::Leaf(id)], vec![0.5, 0.5])
                } else {
                    (vec![LayoutNode::Leaf(id), added], vec![0.5, 0.5])
                };
                LayoutNode::Split {
                    direction,
                    children,
                    sizes,
                }
            }
            LayoutNode::Split {
                direction: dir,
                children,
                mut sizes,
            } => {
                let direct = children
                    .iter()
                    .position(|child| matches!(child, LayoutNode::Leaf(id) if id == pane_id));
                if let Some(index) = direct
                    && dir == direction
                {
                    if sizes.len() != children.len() {
                        sizes = vec![1.0; children.len()];
                    }
                    let half = sizes[index] / 2.0;
                    sizes[index] = half;
                    let at = if before { index } else { index + 1 };
                    sizes.insert(at, half);
                    let mut next_children = children;
                    next_children.insert(at, LayoutNode::leaf(new_pane_id));
                    return LayoutNode::Split {
                        direction: dir,
                        children: next_children,
                        sizes,
                    };
                }
                let children = children
                    .into_iter()
                    .map(|child| child.split_pane_inner(pane_id, direction, before, new_pane_id))
                    .collect();
                LayoutNode::Split {
                    direction: dir,
                    children,
                    sizes,
                }
            }
        }
    }

    /// Folds same-direction nested splits into their parent and rescales the
    /// fractions so they sum to 1 again.
    pub fn normalize(self) -> LayoutNode {
        match self {
            LayoutNode::Leaf(id) => LayoutNode::Leaf(id),
            LayoutNode::Split {
                direction,
                children,
                sizes,
            } => normalize_split(direction, children, sizes),
        }
    }

    /// Takes a pane out; its siblings share the room it had. `None` when it
    /// was the only pane. A split left with one child gives way to that child.
    pub fn remove_pane(self, pane_id: &str) -> Option<LayoutNode> {
        match self {
            LayoutNode::Leaf(id) => {
                if id == pane_id {
                    None
                } else {
                    Some(LayoutNode::Leaf(id))
                }
            }
            LayoutNode::Split {
                direction,
                children,
                sizes,
            } => {
                let mut kept_children = Vec::new();
                let mut kept_sizes = Vec::new();
                for (index, child) in children.into_iter().enumerate() {
                    let size = sizes.get(index).copied().unwrap_or(1.0);
                    if let Some(kept) = child.remove_pane(pane_id) {
                        kept_children.push(kept);
                        kept_sizes.push(size);
                    }
                }
                match kept_children.len() {
                    0 => None,
                    1 => kept_children.into_iter().next(),
                    _ => Some(normalize_split(direction, kept_children, kept_sizes)),
                }
            }
        }
    }

    /// Replaces the sizes of the split at `path`. Used while dragging a
    /// splitter so every pointer move is computed from the drag origin.
    pub fn set_split_sizes(&mut self, path: &[usize], new_sizes: &[f32]) -> bool {
        let Some((head, rest)) = path.split_first() else {
            let LayoutNode::Split { sizes, .. } = self else {
                return false;
            };
            if sizes.len() != new_sizes.len() {
                return false;
            }
            *sizes = new_sizes.to_vec();
            return true;
        };
        let LayoutNode::Split { children, .. } = self else {
            return false;
        };
        let Some(child) = children.get_mut(*head) else {
            return false;
        };
        child.set_split_sizes(rest, new_sizes)
    }
}

fn sum_sizes(sizes: &[f32]) -> f32 {
    sizes.iter().copied().sum()
}

fn child_size(sizes: &[f32], index: usize, count: usize) -> f32 {
    if sizes.len() == count {
        sizes.get(index).copied().unwrap_or(1.0)
    } else {
        1.0
    }
}

fn normalize_split(direction: SplitDir, children: Vec<LayoutNode>, sizes: Vec<f32>) -> LayoutNode {
    let count = children.len();
    let mut flat_children = Vec::with_capacity(count);
    let mut flat_sizes = Vec::with_capacity(count);
    for (index, child) in children.into_iter().enumerate() {
        let size = child_size(&sizes, index, count);
        match child.normalize() {
            LayoutNode::Split {
                direction: child_dir,
                children: grand_children,
                sizes: grand_sizes,
            } if child_dir == direction => {
                let total = sum_sizes(&grand_sizes);
                let total = if total > 0.0 { total } else { 1.0 };
                let grand_count = grand_children.len();
                for (grand_index, grand_child) in grand_children.into_iter().enumerate() {
                    let grand_size = if grand_sizes.len() == grand_count {
                        grand_sizes.get(grand_index).copied().unwrap_or(1.0)
                    } else {
                        1.0
                    };
                    flat_children.push(grand_child);
                    flat_sizes.push(size * grand_size / total);
                }
            }
            other => {
                flat_children.push(other);
                flat_sizes.push(size);
            }
        }
    }
    if flat_children.len() == 1 {
        return flat_children.into_iter().next().unwrap();
    }
    let total = sum_sizes(&flat_sizes);
    let total = if total > 0.0 { total } else { 1.0 };
    for size in &mut flat_sizes {
        *size /= total;
    }
    LayoutNode::Split {
        direction,
        children: flat_children,
        sizes: flat_sizes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_flattens_same_direction() {
        let tree = LayoutNode::leaf("a")
            .split_pane("a", SplitSide::Right, "b")
            .split_pane("b", SplitSide::Right, "c");
        match &tree {
            LayoutNode::Split {
                direction: SplitDir::Row,
                children,
                sizes,
            } => {
                assert_eq!(children.len(), 3);
                assert_eq!(sizes.len(), 3);
                assert!((sizes.iter().sum::<f32>() - 1.0).abs() < 1e-5);
                assert_eq!(tree.pane_ids(), vec!["a", "b", "c"]);
            }
            _ => panic!("expected a row split"),
        }
    }

    #[test]
    fn split_before_inserts_before_leaf() {
        let tree = LayoutNode::leaf("a").split_pane("a", SplitSide::Left, "b");
        assert_eq!(tree.pane_ids(), vec!["b", "a"]);
    }

    #[test]
    fn remove_pane_collapses_remaining_split() {
        let tree = LayoutNode::leaf("a")
            .split_pane("a", SplitSide::Right, "b")
            .split_pane("b", SplitSide::Right, "c");
        let tree = tree.remove_pane("b").expect("two panes remain");
        assert_eq!(tree.pane_ids(), vec!["a", "c"]);
        assert!(matches!(tree, LayoutNode::Split { .. }));
        assert!(tree.remove_pane("a").is_some());
        assert!(LayoutNode::leaf("a").remove_pane("a").is_none());
    }

    #[test]
    fn pane_pixels_match_split_fractions_and_splitters() {
        let tree = LayoutNode::leaf("a").split_pane("a", SplitSide::Right, "b");
        let pixels = tree.pane_pixels(805.0, 400.0, 5.0);
        assert_eq!(pixels.len(), 2);
        assert!((pixels[0].1 - 400.0).abs() < 1e-4);
        assert!((pixels[1].1 - 400.0).abs() < 1e-4);
        assert!((pixels[0].2 - 400.0).abs() < 1e-4);
        assert!((pixels[1].2 - 400.0).abs() < 1e-4);
    }
}
