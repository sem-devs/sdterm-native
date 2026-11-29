//! How a workspace arranges its terminals.
//!
//! The Electron app used CSS grid cells; here a layout is a small tree of splits that the window
//! draws with nested flex boxes. The rules are the same: what "auto" means for a given count, a
//! short last row that stretches, quarters with open spots, one big terminal and a few small ones.
//!
//! Every split can be resized: each boundary between two neighbours is a line the user can drag. The
//! shares a user chose are kept per split, under the split's path in the tree (see [`Sizes`]), and
//! win over the layout's own proportions for as long as the split still has the same children.

use std::collections::HashMap;

use crate::model::{FreeRect, LayoutId};

/// What the user dragged: the share of each child of a split (adding up to 1), by the split's path.
pub type Sizes = HashMap<String, Vec<f32>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// Children side by side (columns).
    Horizontal,
    /// Children stacked (rows).
    Vertical,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// The terminal at this position in the workspace's list.
    Pane(usize),
    /// An open spot (quarters): one click starts a terminal there.
    Open,
    Split {
        axis: Axis,
        /// Where this split is in the tree, the key of its shares in [`Sizes`]: "0" for the root,
        /// "0.1" for the second child of the root, and so on.
        path: String,
        /// Each child with its share of the space. The shares are weights: only their ratio counts.
        children: Vec<(f32, Node)>,
    },
}

/// What "auto" means for a given number of terminals; quarters give way to a grid past four.
pub fn resolve(layout: LayoutId, count: usize) -> LayoutId {
    match layout {
        LayoutId::Quarters if count > 4 => LayoutId::Grid,
        // Free has no tree of its own: the one "auto" would give is where it starts from.
        LayoutId::Auto | LayoutId::Free => match count {
            0..=2 => LayoutId::Columns,
            3 => LayoutId::MainLeft,
            _ => LayoutId::Grid,
        },
        other => other,
    }
}

/// The least a terminal keeps of its split when a line is dragged: a tenth of it.
const MIN_SHARE: f32 = 0.1;

/// The limits of the one stored split of older files (the first divider of a two-region layout).
const MIN_SPLIT: f32 = 0.2;
const MAX_SPLIT: f32 = 0.8;

fn clamp_split(split: Option<f64>, default: f32) -> f32 {
    split.map_or(default, |s| s as f32).clamp(MIN_SPLIT, MAX_SPLIT)
}

/// A split with the given children and weights; its path is filled in afterwards.
fn split_of(axis: Axis, children: Vec<(f32, Node)>) -> Node {
    Node::Split { axis, path: String::new(), children }
}

fn equal(axis: Axis, nodes: Vec<Node>) -> Node {
    if nodes.len() == 1 {
        return nodes.into_iter().next().unwrap();
    }
    split_of(axis, nodes.into_iter().map(|n| (1.0, n)).collect())
}

/// Gives every split its path and puts the shares the user chose over the layout's own, for the
/// splits that still have as many children as when they were dragged.
fn settle(node: &mut Node, path: String, sizes: &Sizes) {
    let Node::Split { path: own, children, .. } = node else { return };
    if let Some(kept) = sizes.get(&path) {
        let usable = kept.len() == children.len() && kept.iter().all(|w| w.is_finite() && *w > 0.0);
        if usable {
            for ((weight, _), kept) in children.iter_mut().zip(kept) {
                *weight = *kept;
            }
        }
    }
    for (i, (_, child)) in children.iter_mut().enumerate() {
        settle(child, format!("{path}.{i}"), sizes);
    }
    *own = path;
}

/// The tree of a layout. `split` is the one number older files stored for the first line of a
/// layout with two regions; `sizes` are the shares the user dragged, which win over it.
pub fn compute(layout: LayoutId, count: usize, split: Option<f64>, sizes: &Sizes) -> Node {
    let mut tree = default_tree(layout, count, split);
    settle(&mut tree, "0".to_string(), sizes);
    tree
}

fn default_tree(layout: LayoutId, count: usize, split: Option<f64>) -> Node {
    let n = count.max(1);
    let layout = resolve(layout, n);
    if n == 1 && layout != LayoutId::Quarters {
        return Node::Pane(0);
    }
    let panes = |from: usize| (from..n).map(Node::Pane).collect::<Vec<_>>();

    match layout {
        LayoutId::Columns | LayoutId::Rows => {
            let axis = if layout == LayoutId::Columns { Axis::Horizontal } else { Axis::Vertical };
            if n == 2 {
                let s = clamp_split(split, 0.5);
                split_of(axis, vec![(s, Node::Pane(0)), (1.0 - s, Node::Pane(1))])
            } else {
                equal(axis, panes(0))
            }
        }
        LayoutId::Grid => {
            let cols = match n {
                1..=2 => n,
                3..=4 => 2,
                _ => 3,
            };
            let mut rows = Vec::new();
            for start in (0..n).step_by(cols) {
                let end = (start + cols).min(n);
                let k = end - start;
                let mut children: Vec<(f32, Node)> =
                    (start..end).map(|i| (1.0, Node::Pane(i))).collect();
                // A short last row: its last terminal stretches over the missing columns.
                if k < cols {
                    if let Some(last) = children.last_mut() {
                        last.0 = (cols - k + 1) as f32;
                    }
                }
                rows.push(if k == 1 {
                    children.remove(0).1
                } else {
                    split_of(Axis::Horizontal, children)
                });
            }
            equal(Axis::Vertical, rows)
        }
        LayoutId::Quarters => {
            // Always four equal spots in reading order. Spots without a terminal stay open.
            let spot = |i: usize| if i < n { Node::Pane(i) } else { Node::Open };
            equal(
                Axis::Vertical,
                vec![
                    equal(Axis::Horizontal, vec![spot(0), spot(1)]),
                    equal(Axis::Horizontal, vec![spot(2), spot(3)]),
                ],
            )
        }
        LayoutId::MainLeft | LayoutId::MainRight => {
            let s = clamp_split(split, 0.6);
            let rest = equal(Axis::Vertical, panes(1));
            if layout == LayoutId::MainLeft {
                split_of(Axis::Horizontal, vec![(s, Node::Pane(0)), (1.0 - s, rest)])
            } else {
                split_of(Axis::Horizontal, vec![(1.0 - s, rest), (s, Node::Pane(0))])
            }
        }
        LayoutId::MainTop => {
            let s = clamp_split(split, 0.6);
            split_of(
                Axis::Vertical,
                vec![(s, Node::Pane(0)), (1.0 - s, equal(Axis::Horizontal, panes(1)))],
            )
        }
        LayoutId::Auto | LayoutId::Free => unreachable!("resolved above"),
    }
}

/// The shares of a split as fractions that add up to 1.
pub fn normalized(weights: &[f32]) -> Vec<f32> {
    let total: f32 = weights.iter().sum();
    weights.iter().map(|w| w / total).collect()
}

/// Where the lines between the children of a split are, as fractions of the split from its start:
/// one less than there are children.
pub fn boundaries(weights: &[f32]) -> Vec<f32> {
    let mut at = 0.0;
    let shares = normalized(weights);
    shares[..shares.len().saturating_sub(1)]
        .iter()
        .map(|w| {
            at += w;
            at
        })
        .collect()
}

/// The shares after the line between child `index` and the next was dragged to `pointer` (a
/// fraction of the whole split). Only those two neighbours change, and neither gets thinner than
/// a tenth of the split, so the line never runs over the next one.
pub fn drag_boundary(weights: &[f32], index: usize, pointer: f32) -> Vec<f32> {
    let mut shares = normalized(weights);
    if index + 1 >= shares.len() {
        return shares;
    }
    let start: f32 = shares[..index].iter().sum();
    let pair = shares[index] + shares[index + 1];
    let least = MIN_SHARE.min(pair / 2.0);
    let first = (pointer - start).clamp(least, pair - least);
    shares[index] = first;
    shares[index + 1] = pair - first;
    shares
}

// ---- Free layout ---------------------------------------------------------------------------------

/// The least a floating terminal keeps of the area, in each direction.
pub const MIN_FREE: f32 = 0.12;

/// Which sides of a floating terminal a drag moves. None of them at all is moving the whole terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Edges {
    pub left: bool,
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
}

/// Where each terminal of a tree sits, as fractions of the area, by its position in the workspace.
/// Open spots have no terminal and give nothing.
pub fn tree_rects(node: &Node, count: usize) -> Vec<Option<FreeRect>> {
    fn walk(node: &Node, area: FreeRect, out: &mut [Option<FreeRect>]) {
        match node {
            Node::Pane(i) => {
                if let Some(slot) = out.get_mut(*i) {
                    *slot = Some(area);
                }
            }
            Node::Open => {}
            Node::Split { axis, children, .. } => {
                let total: f32 = children.iter().map(|(w, _)| *w).sum();
                let mut at = 0.0;
                for (weight, child) in children {
                    let share = weight / total;
                    let part = match axis {
                        Axis::Horizontal => FreeRect { x: area.x + area.w * at, w: area.w * share, ..area },
                        Axis::Vertical => FreeRect { y: area.y + area.h * at, h: area.h * share, ..area },
                    };
                    walk(child, part, out);
                    at += share;
                }
            }
        }
    }
    let mut out = vec![None; count];
    walk(node, FreeRect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, &mut out);
    out
}

/// The terminals laid out as `layout` would, as floating rectangles (the start of a free layout, and
/// what "tidy up" gives back). `None` for a position nothing sits in.
pub fn tiled_rects(layout: LayoutId, count: usize, split: Option<f64>, sizes: &Sizes) -> Vec<Option<FreeRect>> {
    tree_rects(&compute(layout, count, split, sizes), count)
}

/// Where a new floating terminal goes: each one a little lower and to the right of the last, so
/// none hides the title of another.
pub fn cascade(index: usize) -> FreeRect {
    let step = (index % 8) as f32;
    FreeRect { x: 0.04 + 0.035 * step, y: 0.04 + 0.05 * step, w: 0.5, h: 0.55 }
}

/// A terminal moved by `dx` and `dy` (fractions of the area), kept inside the area.
pub fn move_rect(start: FreeRect, dx: f32, dy: f32) -> FreeRect {
    FreeRect {
        x: (start.x + dx).clamp(0.0, 1.0 - start.w),
        y: (start.y + dy).clamp(0.0, 1.0 - start.h),
        ..start
    }
}

/// A terminal with the given sides dragged by `dx` and `dy`. The opposite sides stay where they are,
/// the terminal never gets smaller than [`MIN_FREE`] and never leaves the area.
pub fn resize_rect(start: FreeRect, grab: Edges, dx: f32, dy: f32) -> FreeRect {
    let (mut left, mut top) = (start.x, start.y);
    let (mut right, mut bottom) = (start.x + start.w, start.y + start.h);
    if grab.left {
        left = (left + dx).clamp(0.0, right - MIN_FREE);
    }
    if grab.right {
        right = (right + dx).clamp(left + MIN_FREE, 1.0);
    }
    if grab.top {
        top = (top + dy).clamp(0.0, bottom - MIN_FREE);
    }
    if grab.bottom {
        bottom = (bottom + dy).clamp(top + MIN_FREE, 1.0);
    }
    FreeRect { x: left, y: top, w: right - left, h: bottom - top }
}

/// The terminals a tree draws, in the order they appear, and how many open spots it has.
pub fn leaves(node: &Node) -> (Vec<usize>, usize) {
    fn walk(node: &Node, panes: &mut Vec<usize>, open: &mut usize) {
        match node {
            Node::Pane(i) => panes.push(*i),
            Node::Open => *open += 1,
            Node::Split { children, .. } => children.iter().for_each(|(_, c)| walk(c, panes, open)),
        }
    }
    let (mut panes, mut open) = (Vec::new(), 0);
    walk(node, &mut panes, &mut open);
    (panes, open)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::LAYOUTS;

    fn shown(node: &Node) -> Vec<usize> {
        let mut v = leaves(node).0;
        v.sort_unstable();
        v
    }

    fn tree(layout: LayoutId, n: usize) -> Node {
        compute(layout, n, None, &Sizes::new())
    }

    /// Every split of a tree with its path and weights.
    fn splits(node: &Node, found: &mut Vec<(String, Vec<f32>)>) {
        if let Node::Split { path, children, .. } = node {
            found.push((path.clone(), children.iter().map(|(w, _)| *w).collect()));
            children.iter().for_each(|(_, c)| splits(c, found));
        }
    }

    #[test]
    fn every_layout_shows_every_terminal_exactly_once() {
        for layout in LAYOUTS {
            for n in 1..=9 {
                for split in [None, Some(0.3)] {
                    let tree = compute(layout, n, split, &Sizes::new());
                    assert_eq!(shown(&tree), (0..n).collect::<Vec<_>>(), "{layout:?} with {n}");
                }
            }
        }
    }

    #[test]
    fn auto_follows_the_count() {
        assert_eq!(resolve(LayoutId::Auto, 1), LayoutId::Columns);
        assert_eq!(resolve(LayoutId::Auto, 2), LayoutId::Columns);
        assert_eq!(resolve(LayoutId::Auto, 3), LayoutId::MainLeft);
        assert_eq!(resolve(LayoutId::Auto, 4), LayoutId::Grid);
        assert_eq!(resolve(LayoutId::Auto, 9), LayoutId::Grid);
    }

    #[test]
    fn quarters_keep_four_spots_and_open_the_free_ones() {
        for n in 1..=4 {
            let (panes, open) = leaves(&tree(LayoutId::Quarters, n));
            assert_eq!(panes.len() + open, 4, "{n} terminals");
            assert_eq!(open, 4 - n);
        }
        // Past four it becomes a grid with no open spots.
        assert_eq!(leaves(&tree(LayoutId::Quarters, 5)).1, 0);
    }

    #[test]
    fn a_short_last_row_stretches() {
        // Five terminals in a grid of three columns: the last row has two, the last one wider.
        let Node::Split { children, .. } = tree(LayoutId::Grid, 5) else { panic!() };
        let Node::Split { children: last_row, .. } = &children[1].1 else { panic!() };
        assert_eq!(last_row.len(), 2);
        assert_eq!(last_row[0].0, 1.0);
        assert_eq!(last_row[1].0, 2.0);
    }

    #[test]
    fn every_split_of_every_layout_has_its_own_path() {
        for layout in LAYOUTS {
            for n in 1..=9 {
                let mut found = Vec::new();
                splits(&tree(layout, n), &mut found);
                let mut paths: Vec<_> = found.iter().map(|(p, _)| p.clone()).collect();
                assert!(paths.iter().all(|p| p.starts_with('0')), "{layout:?} with {n}");
                paths.sort();
                paths.dedup();
                assert_eq!(paths.len(), found.len(), "{layout:?} with {n}: paths are not unique");
            }
        }
    }

    #[test]
    fn the_stored_split_is_kept_within_limits() {
        let Node::Split { children, .. } = compute(LayoutId::Columns, 2, Some(0.95), &Sizes::new())
        else {
            panic!()
        };
        assert!((children[0].0 - 0.8).abs() < 1e-6);
    }

    #[test]
    fn the_shares_a_user_dragged_win_over_the_layout() {
        // A grid of four: two rows of two. Make the second row taller and the first row's columns uneven.
        let mut sizes = Sizes::new();
        sizes.insert("0".into(), vec![0.3, 0.7]);
        sizes.insert("0.0".into(), vec![0.25, 0.75]);
        let mut found = Vec::new();
        splits(&compute(LayoutId::Grid, 4, None, &sizes), &mut found);
        let weights = |path: &str| found.iter().find(|(p, _)| p == path).unwrap().1.clone();
        assert_eq!(weights("0"), vec![0.3, 0.7]);
        assert_eq!(weights("0.0"), vec![0.25, 0.75]);
        // The split nobody touched keeps the layout's own shares.
        assert_eq!(weights("0.1"), vec![1.0, 1.0]);
    }

    #[test]
    fn shares_for_a_split_that_changed_are_dropped() {
        // Three columns were dragged; with a fourth terminal the split has four children.
        let mut sizes = Sizes::new();
        sizes.insert("0".into(), vec![0.2, 0.3, 0.5]);
        let mut found = Vec::new();
        splits(&compute(LayoutId::Columns, 4, None, &sizes), &mut found);
        assert_eq!(found[0].1, vec![1.0; 4]);
        // Nonsense in a hand edited file is ignored too.
        for bad in [vec![0.0, 1.0], vec![-1.0, 2.0], vec![f32::NAN, 1.0]] {
            let mut sizes = Sizes::new();
            sizes.insert("0".into(), bad);
            let mut found = Vec::new();
            splits(&compute(LayoutId::Columns, 2, None, &sizes), &mut found);
            assert_eq!(found[0].1, vec![0.5, 0.5]);
        }
    }

    #[test]
    fn dragging_a_line_moves_it_between_its_two_neighbours() {
        let thirds = [1.0, 1.0, 1.0];
        let moved = drag_boundary(&thirds, 0, 0.2);
        assert!((moved[0] - 0.2).abs() < 1e-6);
        assert!((moved[1] - (2.0 / 3.0 - 0.2)).abs() < 1e-6);
        assert!((moved.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        // The third one did not move.
        assert!((moved[2] - 1.0 / 3.0).abs() < 1e-6);

        // The second line, dragged right, takes from the third.
        let moved = drag_boundary(&thirds, 1, 0.8);
        assert!((moved[0] - 1.0 / 3.0).abs() < 1e-6);
        assert!((moved[1] - (0.8 - 1.0 / 3.0)).abs() < 1e-6);
        assert!((moved[2] - 0.2).abs() < 1e-6);
    }

    #[test]
    fn a_line_never_squeezes_a_terminal_below_a_tenth() {
        let halves = [1.0, 1.0];
        let far_left = drag_boundary(&halves, 0, -3.0);
        let far_right = drag_boundary(&halves, 0, 4.0);
        assert!((far_left[0] - 0.1).abs() < 1e-6);
        assert!((far_right[1] - 0.1).abs() < 1e-6);
        // It does not run over the next line: the neighbour on the far side keeps its share.
        let thirds = [1.0, 1.0, 1.0];
        let pushed = drag_boundary(&thirds, 0, 0.99);
        assert!((pushed[2] - 1.0 / 3.0).abs() < 1e-6);
        assert!(pushed[1] >= 0.1 - 1e-6);
    }

    #[test]
    fn lines_sit_between_the_children() {
        assert!(boundaries(&[1.0]).is_empty());
        let at = boundaries(&[1.0, 1.0, 2.0]);
        assert_eq!(at.len(), 2);
        assert!((at[0] - 0.25).abs() < 1e-6);
        assert!((at[1] - 0.5).abs() < 1e-6);
    }

    fn close(a: FreeRect, b: FreeRect) -> bool {
        (a.x - b.x).abs() < 1e-5 && (a.y - b.y).abs() < 1e-5 && (a.w - b.w).abs() < 1e-5 && (a.h - b.h).abs() < 1e-5
    }

    #[test]
    fn a_tiled_layout_becomes_rectangles_that_fill_the_area_without_overlap() {
        for layout in LAYOUTS {
            for n in 1..=9 {
                let rects = tiled_rects(layout, n, None, &Sizes::new());
                assert_eq!(rects.len(), n);
                let rects: Vec<FreeRect> = rects.into_iter().map(|r| r.expect("every terminal has a place")).collect();
                let area: f32 = rects.iter().map(|r| r.w * r.h).sum();
                // Quarters leave open spots, so only the other layouts fill everything.
                if layout != LayoutId::Quarters {
                    assert!((area - 1.0).abs() < 1e-4, "{layout:?} with {n}: {area}");
                }
                for (i, a) in rects.iter().enumerate() {
                    for b in &rects[i + 1..] {
                        let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
                        let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
                        assert!(w <= 1e-4 || h <= 1e-4, "{layout:?} with {n}: two terminals overlap");
                    }
                }
            }
        }
    }

    #[test]
    fn two_columns_are_two_halves() {
        let rects = tiled_rects(LayoutId::Columns, 2, None, &Sizes::new());
        assert!(close(rects[0].unwrap(), FreeRect { x: 0.0, y: 0.0, w: 0.5, h: 1.0 }));
        assert!(close(rects[1].unwrap(), FreeRect { x: 0.5, y: 0.0, w: 0.5, h: 1.0 }));
    }

    #[test]
    fn a_dragged_split_carries_over_to_the_free_layout() {
        let mut sizes = Sizes::new();
        sizes.insert("0".into(), vec![0.3, 0.7]);
        let rects = tiled_rects(LayoutId::Columns, 2, None, &sizes);
        assert!(close(rects[0].unwrap(), FreeRect { x: 0.0, y: 0.0, w: 0.3, h: 1.0 }));
        assert!(close(rects[1].unwrap(), FreeRect { x: 0.3, y: 0.0, w: 0.7, h: 1.0 }));
    }

    #[test]
    fn moving_a_terminal_keeps_it_inside_the_area() {
        let start = FreeRect { x: 0.1, y: 0.1, w: 0.4, h: 0.4 };
        assert!(close(move_rect(start, 0.2, 0.1), FreeRect { x: 0.3, y: 0.2, w: 0.4, h: 0.4 }));
        assert!(close(move_rect(start, -5.0, -5.0), FreeRect { x: 0.0, y: 0.0, w: 0.4, h: 0.4 }));
        assert!(close(move_rect(start, 5.0, 5.0), FreeRect { x: 0.6, y: 0.6, w: 0.4, h: 0.4 }));
    }

    #[test]
    fn resizing_moves_only_the_dragged_sides() {
        let start = FreeRect { x: 0.2, y: 0.2, w: 0.4, h: 0.4 };
        let corner = Edges { right: true, bottom: true, ..Default::default() };
        assert!(close(resize_rect(start, corner, 0.1, 0.2), FreeRect { x: 0.2, y: 0.2, w: 0.5, h: 0.6 }));
        let top_left = Edges { left: true, top: true, ..Default::default() };
        assert!(close(resize_rect(start, top_left, 0.1, 0.1), FreeRect { x: 0.3, y: 0.3, w: 0.3, h: 0.3 }));
        // A side alone leaves the other direction alone.
        let right = Edges { right: true, ..Default::default() };
        assert!(close(resize_rect(start, right, 0.1, 0.9), FreeRect { x: 0.2, y: 0.2, w: 0.5, h: 0.4 }));
    }

    #[test]
    fn resizing_never_goes_below_the_minimum_or_outside_the_area() {
        let start = FreeRect { x: 0.2, y: 0.2, w: 0.4, h: 0.4 };
        let all = Edges { left: true, top: true, right: true, bottom: true };
        let squeezed = resize_rect(start, Edges { right: true, ..Default::default() }, -5.0, 0.0);
        assert!((squeezed.w - MIN_FREE).abs() < 1e-5 && (squeezed.x - 0.2).abs() < 1e-5);
        let from_left = resize_rect(start, Edges { left: true, ..Default::default() }, 5.0, 0.0);
        assert!((from_left.w - MIN_FREE).abs() < 1e-5 && (from_left.x + from_left.w - 0.6).abs() < 1e-5);
        let out = resize_rect(start, all, -5.0, -5.0);
        assert!(out.x >= 0.0 && out.y >= 0.0);
        let big = resize_rect(start, Edges { right: true, bottom: true, ..Default::default() }, 5.0, 5.0);
        assert!(big.x + big.w <= 1.0 + 1e-6 && big.y + big.h <= 1.0 + 1e-6);
    }

    #[test]
    fn new_floating_terminals_do_not_stack_exactly() {
        let rects: Vec<FreeRect> = (0..8).map(cascade).collect();
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[i + 1..] {
                assert!(a.x != b.x || a.y != b.y);
            }
            assert!(a.x + a.w <= 1.0 && a.y + a.h <= 1.0);
        }
    }
}
