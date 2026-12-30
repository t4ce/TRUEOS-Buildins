use alloc::vec::Vec;
use core::f64::consts::PI;
use crate::math::{cos, round, sin};

#[derive(Clone, Copy, Debug, Default)]
pub struct WorldPos {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutMode {
    Tree,
    Balanced,
    Radial,
}

#[derive(Clone, Copy, Debug)]
pub struct LayoutNode {
    pub id: usize,
    pub parent: Option<usize>,
    pub depth: usize,
    pub visual_width: usize,
    pub is_dir: bool,
}

const DENSE_CHILD_CAP: usize = 32;
const DENSE_LANE_GAP: i32 = 4;
const FOLDER_ROW_DISTANCE: i32 = 3; // two empty terminal rows between folder roots

/// Compact left-to-right forest layout.
///
/// The mount root (node 0) is structural and hidden. Its children are laid out
/// as independent islands. Files may sit on adjacent rows. Folder sibling roots
/// keep two empty rows between them because folder drop hitboxes extend one row
/// above/below the visible label. Large sibling sets wrap after 32 children into
/// additional X lanes instead of becoming an unbounded vertical wall.
pub fn tree_layout(nodes: &[LayoutNode], column_gap: i32) -> Vec<WorldPos> {
    if nodes.is_empty() {
        return Vec::new();
    }

    let children = child_table(nodes);
    let depth_x = depth_columns(nodes, column_gap.max(2));
    let mut engine = TreeEngine {
        nodes,
        children: &children,
        depth_x,
        positions: vec![WorldPos::default(); nodes.len()],
    };

    engine.place_subtree(0, 0, 0);

    // Normalize around the hidden mount root so camera (0,0) is a stable center
    // while the first visible generation still begins at world x=0.
    let root = engine.positions[0];
    for pos in &mut engine.positions {
        pos.x -= root.x;
        pos.y -= root.y;
    }

    engine.positions
}

/// Balanced two-sided forest layout.
///
/// The hidden mount root sits at the center. Its visible children are split
/// between the left and right sides using a cheap subtree-height estimate so
/// both halves carry roughly the same vertical mass. Each side then grows
/// outward with the same column-aligned hierarchy and edge routing as
/// [`tree_layout`]; no subtree is ever separated from its parent across sides.
pub fn balanced_layout(nodes: &[LayoutNode], column_gap: i32) -> Vec<WorldPos> {
    if nodes.is_empty() {
        return Vec::new();
    }

    let children = child_table(nodes);
    let mut positions = vec![WorldPos::default(); nodes.len()];
    let top = &children[0];
    if top.is_empty() {
        return positions;
    }

    let heights = subtree_heights(nodes, &children);
    let (left_top, right_top) = split_top_children(top, &heights);
    let gap = column_gap.max(2);
    let left_depth_x = side_depth_columns(nodes, &children, &left_top, gap);
    let right_depth_x = side_depth_columns(nodes, &children, &right_top, gap);

    let mut right_engine = TreeEngine {
        nodes,
        children: &children,
        depth_x: right_depth_x,
        positions: vec![WorldPos::default(); nodes.len()],
    };
    let right_placement = right_engine.place_forest(&right_top, 0, 0);

    let mut left_engine = TreeEngine {
        nodes,
        children: &children,
        depth_x: left_depth_x,
        positions: vec![WorldPos::default(); nodes.len()],
    };
    let left_placement = left_engine.place_forest(&left_top, 0, 0);

    // Keep the two sides separated by a normal column gap centered on the
    // hidden mount root, then mirror the left columns so both sides grow
    // outward away from the center.
    let right_edge = gap / 2;
    let left_edge = -(gap - gap / 2);
    let right_center_y = right_placement.root_y;
    let left_center_y = left_placement.root_y;

    for &id in &right_top {
        apply_side_positions(
            id,
            nodes,
            &children,
            &right_engine.positions,
            &mut positions,
            right_edge,
            right_center_y,
            false,
        );
    }
    for &id in &left_top {
        apply_side_positions(
            id,
            nodes,
            &children,
            &left_engine.positions,
            &mut positions,
            left_edge,
            left_center_y,
            true,
        );
    }

    positions
}

/// Weighted radial forest inspired by the attached Braille prototype.
///
/// Direct children of the hidden mount root own angular sectors proportional to
/// subtree leaf weight. Descendants remain inside a narrowing local sector and
/// move outward by depth. X is stretched because terminal cells are taller than
/// they are wide, which makes the result appear much closer to circular.
pub fn radial_layout(nodes: &[LayoutNode], spacing: i32) -> Vec<WorldPos> {
    if nodes.is_empty() {
        return Vec::new();
    }

    let children = child_table(nodes);
    let mut positions = vec![WorldPos::default(); nodes.len()];
    let radial_step = 3.0 + spacing.max(6) as f64 * 0.45;
    let x_aspect = 2.15_f64;
    let y_aspect = 0.88_f64;

    let top = &children[0];
    if top.is_empty() {
        return positions;
    }

    // Grow the first visible ring when the mount itself has many children.
    // Radial world-space is unbounded, so a wide ring is preferable to labels
    // colliding around a tiny fixed circumference.
    let top_units = top
        .iter()
        .map(|&id| nodes[id].visual_width.clamp(3, 24) + 2)
        .sum::<usize>() as f64;
    let base_radius = radial_step.max(top_units / (PI * 2.0 * 1.35));

    let weights: Vec<usize> = top
        .iter()
        .map(|&id| subtree_weight(id, &children))
        .collect();
    let total = weights.iter().sum::<usize>().max(1) as f64;

    // -PI makes a single top-level island start on the right rather than below
    // the camera center, while multiple islands still fill the full circle.
    let mut cursor = -PI;
    for (&child, &weight) in top.iter().zip(weights.iter()) {
        let span = (weight as f64 / total) * PI * 2.0;
        place_radial(
            child,
            cursor,
            cursor + span,
            &children,
            nodes,
            &mut positions,
            base_radius,
            radial_step,
            x_aspect,
            y_aspect,
        );
        cursor += span;
    }

    positions
}

fn child_table(nodes: &[LayoutNode]) -> Vec<Vec<usize>> {
    let mut children = vec![Vec::new(); nodes.len()];
    for node in nodes {
        if let Some(parent) = node.parent {
            if parent < children.len() {
                children[parent].push(node.id);
            }
        }
    }
    children
}

fn depth_columns(nodes: &[LayoutNode], column_gap: i32) -> Vec<i32> {
    let max_depth = nodes.iter().map(|n| n.depth).max().unwrap_or(0);
    let mut widths = vec![1_i32; max_depth + 1];
    for node in nodes {
        widths[node.depth] = widths[node.depth].max(node.visual_width as i32);
    }

    let mut x = vec![0_i32; max_depth + 1];
    if max_depth >= 1 {
        // The hidden root does not consume a visible column.
        x[1] = 0;
    }
    for depth in 2..=max_depth {
        x[depth] = x[depth - 1] + widths[depth - 1] + column_gap;
    }
    x
}

fn side_depth_columns(
    nodes: &[LayoutNode],
    children: &[Vec<usize>],
    top: &[usize],
    column_gap: i32,
) -> Vec<i32> {
    let max_depth_all = nodes.iter().map(|n| n.depth).max().unwrap_or(0);
    let mut widths = vec![1_i32; max_depth_all + 1];
    let mut stack: Vec<usize> = top.to_vec();
    while let Some(id) = stack.pop() {
        let Some(node) = nodes.get(id) else {
            continue;
        };
        if node.depth < widths.len() {
            widths[node.depth] = widths[node.depth].max(node.visual_width as i32);
        }
        for &child in &children[id] {
            stack.push(child);
        }
    }

    let mut x = vec![0_i32; max_depth_all + 1];
    if max_depth_all >= 1 {
        x[1] = 0;
    }
    for depth in 2..=max_depth_all {
        x[depth] = x[depth - 1] + widths[depth - 1] + column_gap;
    }
    x
}

/// Cheap post-order estimate of the vertical rows a subtree will occupy.
/// Leaves take one row; sibling subtrees accumulate, with the same folder
/// separator that the tree engine uses. This intentionally ignores exact
/// centering so distribution stays O(nodes) and never changes hierarchy edges.
fn subtree_heights(nodes: &[LayoutNode], children: &[Vec<usize>]) -> Vec<i32> {
    let mut heights = vec![0_i32; nodes.len()];
    fn visit(
        id: usize,
        nodes: &[LayoutNode],
        children: &[Vec<usize>],
        heights: &mut [i32],
    ) -> i32 {
        if heights[id] > 0 {
            return heights[id];
        }
        let kids = &children[id];
        if kids.is_empty() {
            heights[id] = 1;
            return 1;
        }
        let mut total = 0_i32;
        for (index, &kid) in kids.iter().enumerate() {
            total += visit(kid, nodes, children, heights);
            if index + 1 < kids.len() && nodes[kid].is_dir {
                total += 1;
            }
        }
        let height = total.max(1);
        heights[id] = height;
        height
    }

    for id in 0..nodes.len() {
        visit(id, nodes, children, &mut heights);
    }
    heights
}

fn split_top_children(
    top: &[usize],
    heights: &[i32],
) -> (Vec<usize>, Vec<usize>) {
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut left_weight = 0_i32;
    let mut right_weight = 0_i32;
    for &id in top {
        let weight = heights.get(id).copied().unwrap_or(1).max(1);
        if right_weight <= left_weight {
            right.push(id);
            right_weight += weight;
        } else {
            left.push(id);
            left_weight += weight;
        }
    }
    (left, right)
}

fn apply_side_positions(
    id: usize,
    nodes: &[LayoutNode],
    children: &[Vec<usize>],
    engine_positions: &[WorldPos],
    positions: &mut [WorldPos],
    edge: i32,
    center_y: i32,
    mirror: bool,
) {
    let local = engine_positions[id];
    let x = if mirror {
        edge - local.x - nodes[id].visual_width as i32
    } else {
        edge + local.x
    };
    positions[id] = WorldPos {
        x,
        y: local.y - center_y,
    };
    for &child in &children[id] {
        apply_side_positions(
            child,
            nodes,
            children,
            engine_positions,
            positions,
            edge,
            center_y,
            mirror,
        );
    }
}

#[derive(Clone, Copy, Debug)]
struct Placement {
    root_y: i32,
    bottom_y: i32,
    max_x: i32,
}

struct TreeEngine<'a> {
    nodes: &'a [LayoutNode],
    children: &'a [Vec<usize>],
    depth_x: Vec<i32>,
    positions: Vec<WorldPos>,
}

impl TreeEngine<'_> {
    fn place_forest(&mut self, top: &[usize], top_y: i32, x_bias: i32) -> Placement {
        if top.len() <= DENSE_CHILD_CAP {
            self.place_linear_children(top, top_y, x_bias)
        } else {
            self.place_dense_children(top, top_y, x_bias)
        }
    }

    fn place_subtree(&mut self, id: usize, top_y: i32, x_bias: i32) -> Placement {
        let node = self.nodes[id];
        let x = self.depth_x.get(node.depth).copied().unwrap_or(0) + x_bias;
        let child_ids = self.children[id].clone();

        if child_ids.is_empty() {
            self.positions[id] = WorldPos { x, y: top_y };
            return Placement {
                root_y: top_y,
                bottom_y: top_y,
                max_x: x + node.visual_width as i32,
            };
        }

        let group = if child_ids.len() <= DENSE_CHILD_CAP {
            self.place_linear_children(&child_ids, top_y, x_bias)
        } else {
            self.place_dense_children(&child_ids, top_y, x_bias)
        };

        self.positions[id] = WorldPos { x, y: group.root_y };

        Placement {
            root_y: group.root_y,
            bottom_y: group.bottom_y.max(group.root_y),
            max_x: group.max_x.max(x + node.visual_width as i32),
        }
    }

    fn place_linear_children(&mut self, children: &[usize], top_y: i32, x_bias: i32) -> Placement {
        let mut cursor = top_y;
        let mut previous_folder_y: Option<i32> = None;
        let mut first_root = None;
        let mut last_root = top_y;
        let mut bottom = top_y;
        let mut max_x = i32::MIN;

        for &child in children {
            let mut placed = self.place_subtree(child, cursor, x_bias);

            if self.nodes[child].is_dir {
                if let Some(previous) = previous_folder_y {
                    let required = previous + FOLDER_ROW_DISTANCE;
                    if placed.root_y < required {
                        let delta = required - placed.root_y;
                        self.shift_subtree(child, delta);
                        placed.root_y += delta;
                        placed.bottom_y += delta;
                    }
                }
                previous_folder_y = Some(placed.root_y);
            }

            first_root.get_or_insert(placed.root_y);
            last_root = placed.root_y;
            bottom = bottom.max(placed.bottom_y);
            max_x = max_x.max(placed.max_x);

            // Keep siblings directly adjacent after a subtree's full extent.
            // Folder sibling roots still keep at least two empty rows between
            // their labels through FOLDER_ROW_DISTANCE above, while the tighter
            // cursor removes the extra blank row that made folder rows feel
            // disconnected.
            cursor = placed.bottom_y + 1;
        }

        let first = first_root.unwrap_or(top_y);
        Placement {
            root_y: (first + last_root) / 2,
            bottom_y: bottom,
            max_x: if max_x == i32::MIN { 0 } else { max_x },
        }
    }

    fn place_dense_children(&mut self, children: &[usize], top_y: i32, x_bias: i32) -> Placement {
        let mut lane_bias = 0_i32;
        let mut root_min = i32::MAX;
        let mut root_max = i32::MIN;
        let mut bottom = top_y;
        let mut max_x = i32::MIN;

        for lane in children.chunks(DENSE_CHILD_CAP) {
            let placed = self.place_linear_children(lane, top_y, x_bias + lane_bias);
            root_min = root_min.min(placed.root_y);
            root_max = root_max.max(placed.root_y);
            bottom = bottom.max(placed.bottom_y);
            max_x = max_x.max(placed.max_x);

            let first = lane[0];
            let direct_x = self.depth_x[self.nodes[first].depth] + x_bias + lane_bias;
            let lane_extent = (placed.max_x - direct_x).max(1);
            lane_bias += lane_extent + DENSE_LANE_GAP;
        }

        Placement {
            root_y: if root_min == i32::MAX {
                top_y
            } else {
                (root_min + root_max) / 2
            },
            bottom_y: bottom,
            max_x: if max_x == i32::MIN { 0 } else { max_x },
        }
    }

    fn shift_subtree(&mut self, id: usize, dy: i32) {
        self.positions[id].y += dy;
        let children = self.children[id].clone();
        for child in children {
            self.shift_subtree(child, dy);
        }
    }
}

fn subtree_weight(id: usize, children: &[Vec<usize>]) -> usize {
    if children[id].is_empty() {
        return 1;
    }
    children[id]
        .iter()
        .map(|&child| subtree_weight(child, children))
        .sum::<usize>()
        .max(1)
}

fn place_radial(
    id: usize,
    start: f64,
    end: f64,
    children: &[Vec<usize>],
    nodes: &[LayoutNode],
    positions: &mut [WorldPos],
    base_radius: f64,
    radial_step: f64,
    x_aspect: f64,
    y_aspect: f64,
) {
    let node = nodes[id];
    let angle = (start + end) * 0.5;
    let radius = base_radius + radial_step * node.depth.saturating_sub(1) as f64;
    let cx = cos(angle) * radius * x_aspect;
    let cy = sin(angle) * radius * y_aspect;

    positions[id] = WorldPos {
        x: round(cx - node.visual_width as f64 * 0.5) as i32,
        y: round(cy) as i32,
    };

    let kids = &children[id];
    if kids.is_empty() {
        return;
    }

    // A single huge sector is narrowed around its parent's heading so children
    // continue outward rather than curling all the way back toward the center.
    let midpoint = angle;
    let local_span = (end - start).abs().min(PI * 0.92).max(0.18);
    let local_start = midpoint - local_span * 0.5;
    let local_end = midpoint + local_span * 0.5;

    let weights: Vec<usize> = kids
        .iter()
        .map(|&child| subtree_weight(child, children))
        .collect();
    let total = weights.iter().sum::<usize>().max(1) as f64;
    let mut cursor = local_start;

    for (&child, &weight) in kids.iter().zip(weights.iter()) {
        let span = (weight as f64 / total) * (local_end - local_start);
        place_radial(
            child,
            cursor,
            cursor + span,
            children,
            nodes,
            positions,
            base_radius,
            radial_step,
            x_aspect,
            y_aspect,
        );
        cursor += span;
    }
}

/// Marks direct child edges that can be omitted in tree mode after a dense sibling
/// set wraps into additional X lanes. The first 32-child lane keeps the visual
/// parent connection; later lanes remain internally connected, but their redundant
/// long back-link to the same parent is suppressed.
pub fn tree_suppressed_parent_edges(nodes: &[LayoutNode]) -> Vec<bool> {
    let children = child_table(nodes);
    let mut suppressed = vec![false; nodes.len()];
    for siblings in children {
        if siblings.len() <= DENSE_CHILD_CAP {
            continue;
        }
        for &child in siblings.iter().skip(DENSE_CHILD_CAP) {
            if child < suppressed.len() {
                suppressed[child] = true;
            }
        }
    }
    suppressed
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn node(id: usize, parent: Option<usize>, depth: usize, width: usize, is_dir: bool) -> LayoutNode {
        LayoutNode {
            id,
            parent,
            depth,
            visual_width: width,
            is_dir,
        }
    }

    #[test]
    fn tree_folder_rows_keep_two_empty_rows() {
        let mut nodes = vec![node(0, None, 0, 1, true)];
        for _ in 0..3 {
            let folder_id = nodes.len();
            nodes.push(node(folder_id, Some(0), 1, 8, true));
            for _ in 0..3 {
                let file_id = nodes.len();
                nodes.push(node(file_id, Some(folder_id), 2, 8, false));
            }
        }
        let positions = tree_layout(&nodes, 14);
        // Three children per folder previously pushed folder labels four rows
        // apart; the tighter subtree cursor keeps a three-row step (two empty
        // rows) between folder roots.
        assert_eq!(positions[5].y - positions[1].y, 3);
        assert_eq!(positions[9].y - positions[5].y, 3);

        // Leaf folders also keep two empty rows between them.
        let leaves = vec![
            node(0, None, 0, 1, true),
            node(1, Some(0), 1, 6, true),
            node(2, Some(0), 1, 6, true),
            node(3, Some(0), 1, 6, true),
        ];
        let positions = tree_layout(&leaves, 14);
        assert_eq!(positions[2].y - positions[1].y, 3);
        assert_eq!(positions[3].y - positions[2].y, 3);
    }

    #[test]
    fn balanced_layout_splits_root_children_and_preserves_hierarchy() {
        let mut nodes = vec![node(0, None, 0, 1, true)];
        let mut top_ids = Vec::new();
        for _ in 0..6 {
            let folder_id = nodes.len();
            nodes.push(node(folder_id, Some(0), 1, 10, true));
            top_ids.push(folder_id);
            for _ in 0..2 {
                let file_id = nodes.len();
                nodes.push(node(file_id, Some(folder_id), 2, 10, false));
            }
        }

        let gap = 14_i32;
        let positions = balanced_layout(&nodes, gap);
        let left_top = top_ids.iter().filter(|&&id| positions[id].x < 0).count();
        let right_top = top_ids.iter().filter(|&&id| positions[id].x > 0).count();
        assert_eq!(left_top, 3);
        assert_eq!(right_top, 3);

        for node in &nodes[1..] {
            let Some(parent) = node.parent else { continue };
            if parent == 0 {
                continue;
            }
            let parent_pos = positions[parent];
            let child_pos = positions[node.id];
            let parent_left = parent_pos.x < 0;
            let child_left = child_pos.x < 0;
            assert_eq!(parent_left, child_left, "child {} left parent's side", node.id);
            if child_left {
                assert!(
                    child_pos.x + nodes[node.id].visual_width as i32 <= parent_pos.x - gap,
                    "left child {} must sit outward from parent",
                    node.id
                );
            } else {
                assert!(
                    child_pos.x >= parent_pos.x + nodes[parent].visual_width as i32 + gap,
                    "right child {} must sit outward from parent",
                    node.id
                );
            }
        }

        // Both sides are centered vertically around the hidden root.
        let left_ys: Vec<i32> = top_ids
            .iter()
            .copied()
            .filter(|&id| positions[id].x < 0)
            .map(|id| positions[id].y)
            .collect();
        let right_ys: Vec<i32> = top_ids
            .iter()
            .copied()
            .filter(|&id| positions[id].x > 0)
            .map(|id| positions[id].y)
            .collect();
        assert!(left_ys.iter().any(|&y| y < 0) && left_ys.iter().any(|&y| y > 0));
        assert_eq!(left_ys, right_ys);
    }

    #[test]
    fn balanced_layout_uses_subtree_height_estimate_without_splitting_subtrees() {
        let mut nodes = vec![node(0, None, 0, 1, true)];
        let huge_id = nodes.len();
        nodes.push(node(huge_id, Some(0), 1, 10, true));
        let mut huge_children = Vec::new();
        for _ in 0..8 {
            let file_id = nodes.len();
            nodes.push(node(file_id, Some(huge_id), 2, 10, false));
            huge_children.push(file_id);
        }

        let mut small_ids = Vec::new();
        for _ in 0..3 {
            let folder_id = nodes.len();
            nodes.push(node(folder_id, Some(0), 1, 10, true));
            small_ids.push(folder_id);
            let file_id = nodes.len();
            nodes.push(node(file_id, Some(folder_id), 2, 10, false));
        }

        let positions = balanced_layout(&nodes, 14);
        // The tall subtree anchors the right side so all three short folders
        // settle on the lighter left side; its children move with it.
        assert!(positions[huge_id].x > 0);
        for &id in &huge_children {
            assert!(positions[id].x > positions[huge_id].x);
        }
        for &id in &small_ids {
            assert!(positions[id].x < 0);
        }
    }
}
