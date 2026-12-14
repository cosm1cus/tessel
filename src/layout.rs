//! Dwindle tree (as in Hyprland) in an arena with parent links.
//! Pure code without Win32, covered by tests.
//!
//! Guards against the GlazeWM "No common ancestor" bug (#1186): nodes never live outside the
//! arena, every operation ends with `validate()`, and a broken tree does not crash the
//! program: it is rebuilt from the list of leaves.

use crate::geom::Rect;

pub type WinId = isize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Split {
    /// Children side by side: left | right.
    Horizontal,
    /// Children stacked: top / bottom.
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Debug)]
enum Node {
    Leaf(WinId),
    /// `pinned`: the user chose the direction (Alt+V); otherwise it is derived from the cell shape.
    Split {
        split: Split,
        ratio: f32,
        a: usize,
        b: usize,
        pinned: bool,
    },
}

#[derive(Clone, Debug)]
struct Slot {
    node: Node,
    parent: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct Tree {
    slots: Vec<Option<Slot>>,
    free: Vec<usize>,
    root: Option<usize>,
}

impl Tree {
    pub fn new() -> Tree {
        Tree::default()
    }

    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    pub fn len(&self) -> usize {
        self.leaves().len()
    }

    fn alloc(&mut self, node: Node, parent: Option<usize>) -> usize {
        let slot = Slot { node, parent };
        if let Some(i) = self.free.pop() {
            self.slots[i] = Some(slot);
            i
        } else {
            self.slots.push(Some(slot));
            self.slots.len() - 1
        }
    }

    fn dealloc(&mut self, i: usize) {
        self.slots[i] = None;
        self.free.push(i);
    }

    fn slot(&self, i: usize) -> &Slot {
        self.slots[i].as_ref().expect("live node")
    }

    fn slot_mut(&mut self, i: usize) -> &mut Slot {
        self.slots[i].as_mut().expect("live node")
    }

    fn find_leaf(&self, w: WinId) -> Option<usize> {
        self.slots.iter().enumerate().find_map(|(i, s)| match s {
            Some(Slot { node: Node::Leaf(x), .. }) if *x == w => Some(i),
            _ => None,
        })
    }

    pub fn contains(&self, w: WinId) -> bool {
        self.find_leaf(w).is_some()
    }

    /// Leaves in traversal order (left to right / top to bottom).
    pub fn leaves(&self) -> Vec<WinId> {
        let mut out = vec![];
        if let Some(r) = self.root {
            self.collect(r, &mut out);
        }
        out
    }

    fn collect(&self, i: usize, out: &mut Vec<WinId>) {
        match &self.slot(i).node {
            Node::Leaf(w) => out.push(*w),
            Node::Split { a, b, .. } => {
                let (a, b) = (*a, *b);
                self.collect(a, out);
                self.collect(b, out);
            }
        }
    }

    /// Inserts a window by splitting `target` (or the last leaf) along its longer side.
    /// `area` is the workspace rectangle, used to know the shape of the target leaf.
    pub fn insert(&mut self, w: WinId, target: Option<WinId>, area: Rect, default_ratio: f32) {
        if self.contains(w) {
            return;
        }
        let Some(root) = self.root else {
            self.root = Some(self.alloc(Node::Leaf(w), None));
            return;
        };
        let target_slot = target
            .and_then(|t| self.find_leaf(t))
            .or_else(|| self.leaves().last().and_then(|l| self.find_leaf(*l)))
            .unwrap_or(root);
        // the shape of the target leaf decides the split direction
        let rects = self.rects_by_slot(area);
        let r = rects.iter().find(|(s, _)| *s == target_slot).map(|(_, r)| *r).unwrap_or(area);
        // as in Hyprland: wider than tall -> side by side, otherwise (and for a square) -> stacked
        let split = if r.w > r.h { Split::Horizontal } else { Split::Vertical };

        let parent = self.slot(target_slot).parent;
        let new_leaf = self.alloc(Node::Leaf(w), None);
        let split_node =
            self.alloc(Node::Split { split, ratio: default_ratio, a: target_slot, b: new_leaf, pinned: false }, parent);
        self.slot_mut(target_slot).parent = Some(split_node);
        self.slot_mut(new_leaf).parent = Some(split_node);
        self.replace_child(parent, target_slot, split_node);
        self.check_or_repair(default_ratio);
    }

    /// Replaces the parent's link to `old` with `new` (or the root).
    fn replace_child(&mut self, parent: Option<usize>, old: usize, new: usize) {
        match parent {
            None => self.root = Some(new),
            Some(p) => {
                if let Node::Split { a, b, .. } = &mut self.slot_mut(p).node {
                    if *a == old {
                        *a = new;
                    } else if *b == old {
                        *b = new;
                    }
                }
            }
        }
    }

    pub fn remove(&mut self, w: WinId) -> bool {
        let Some(leaf) = self.find_leaf(w) else { return false };
        let parent = self.slot(leaf).parent;
        self.dealloc(leaf);
        match parent {
            None => self.root = None,
            Some(p) => {
                let sibling = match &self.slot(p).node {
                    Node::Split { a, b, .. } => {
                        if *a == leaf {
                            *b
                        } else {
                            *a
                        }
                    }
                    Node::Leaf(_) => unreachable!("a parent is always a split"),
                };
                let grand = self.slot(p).parent;
                self.slot_mut(sibling).parent = grand;
                self.replace_child(grand, p, sibling);
                self.dealloc(p);
            }
        }
        self.check_or_repair(0.5);
        true
    }

    /// Swaps two windows (within this tree).
    pub fn swap(&mut self, x: WinId, y: WinId) {
        if let (Some(a), Some(b)) = (self.find_leaf(x), self.find_leaf(y)) {
            self.slot_mut(a).node = Node::Leaf(y);
            self.slot_mut(b).node = Node::Leaf(x);
        }
    }

    /// Replaces window `old` with `new` at the same place in the tree.
    pub fn replace(&mut self, old: WinId, new: WinId) -> bool {
        if let Some(a) = self.find_leaf(old) {
            self.slot_mut(a).node = Node::Leaf(new);
            true
        } else {
            false
        }
    }

    /// Toggles the split direction of the window's parent.
    pub fn toggle_split(&mut self, w: WinId) {
        if let Some(leaf) = self.find_leaf(w)
            && let Some(p) = self.slot(leaf).parent
            && let Node::Split { split, pinned, .. } = &mut self.slot_mut(p).node
        {
            *pinned = true;
            *split = match split {
                Split::Horizontal => Split::Vertical,
                Split::Vertical => Split::Horizontal,
            };
        }
    }

    /// Resize: Right = wider, Left = narrower, Down = taller, Up = shorter.
    /// Moves the nearest border of the matching orientation.
    pub fn resize(&mut self, w: WinId, dir: Dir, step: f32) -> bool {
        let Some(mut cur) = self.find_leaf(w) else { return false };
        let want = match dir {
            Dir::Left | Dir::Right => Split::Horizontal,
            Dir::Up | Dir::Down => Split::Vertical,
        };
        let grow = matches!(dir, Dir::Right | Dir::Down);
        while let Some(p) = self.slot(cur).parent {
            if let Node::Split { split, ratio, a, .. } = &mut self.slot_mut(p).node
                && *split == want
            {
                let in_a = *a == cur;
                let delta = if grow == in_a { step } else { -step };
                *ratio = (*ratio + delta).clamp(0.1, 0.9);
                return true;
            }
            cur = p;
        }
        false
    }

    /// Window rectangles. `inner` is the gap between windows.
    pub fn layout(&self, area: Rect, inner: i32) -> Vec<(WinId, Rect)> {
        self.layout_with(area, inner, &Mins::new())
    }

    /// Same, but honouring known minimum window sizes: the split border
    /// shifts so that both sides get enough room (if that is possible at all).
    pub fn layout_with(&self, area: Rect, inner: i32, mins: &Mins) -> Vec<(WinId, Rect)> {
        let mut out = vec![];
        if let Some(r) = self.root {
            self.layout_rec(r, area, inner, mins, &mut out);
        }
        out
    }

    fn layout_rec(&self, i: usize, r: Rect, inner: i32, mins: &Mins, out: &mut Vec<(WinId, Rect)>) {
        match &self.slot(i).node {
            Node::Leaf(w) => out.push((*w, r)),
            Node::Split { split, ratio, a, b, .. } => {
                let (split, ratio, a, b) = (*split, *ratio, *a, *b);
                let min_a = self.min_size(a, split, inner, mins);
                let min_b = self.min_size(b, split, inner, mins);
                let (ra, rb) = split_rect_min(r, split, ratio, inner, min_a, min_b);
                self.layout_rec(a, ra, inner, mins, out);
                self.layout_rec(b, rb, inner, mins, out);
            }
        }
    }

    /// Minimum size of a subtree along the split axis `axis`.
    fn min_size(&self, i: usize, axis: Split, gap: i32, mins: &Mins) -> i32 {
        match &self.slot(i).node {
            Node::Leaf(w) => mins.get(w).map(|m| if axis == Split::Horizontal { m.0 } else { m.1 }).unwrap_or(0),
            Node::Split { split, a, b, .. } => {
                let (ma, mb) = (self.min_size(*a, axis, gap, mins), self.min_size(*b, axis, gap, mins));
                if *split == axis { ma + mb + gap } else { ma.max(mb) }
            }
        }
    }

    /// Direction of unpinned splits comes from the cell shape (as in Hyprland without preserve_split):
    /// the same workspace on a portrait monitor splits top to bottom.
    pub fn reorient(&mut self, area: Rect, gap: i32) {
        if let Some(r) = self.root {
            self.reorient_rec(r, area, gap);
        }
    }

    fn reorient_rec(&mut self, i: usize, r: Rect, gap: i32) {
        let auto = if r.w > r.h { Split::Horizontal } else { Split::Vertical };
        let Node::Split { split, ratio, a, b, pinned } = &mut self.slot_mut(i).node else { return };
        if !*pinned {
            *split = auto;
        }
        let (split, ratio, a, b) = (*split, *ratio, *a, *b);
        let (ra, rb) = split_rect(r, split, ratio, gap);
        self.reorient_rec(a, ra, gap);
        self.reorient_rec(b, rb, gap);
    }

    fn rects_by_slot(&self, area: Rect) -> Vec<(usize, Rect)> {
        self.rects_by_slot_gap(area, 0)
    }

    fn rects_by_slot_gap(&self, area: Rect, gap: i32) -> Vec<(usize, Rect)> {
        let mut out = vec![];
        if let Some(r) = self.root {
            self.rects_rec(r, area, gap, &mut out);
        }
        out
    }

    fn rects_rec(&self, i: usize, r: Rect, gap: i32, out: &mut Vec<(usize, Rect)>) {
        out.push((i, r));
        if let Node::Split { split, ratio, a, b, .. } = &self.slot(i).node {
            let (ra, rb) = split_rect(r, *split, *ratio, gap);
            let (a, b) = (*a, *b);
            self.rects_rec(a, ra, gap, out);
            self.rects_rec(b, rb, gap, out);
        }
    }

    /// Checks tree invariants. Returns a description of the first error.
    pub fn validate(&self) -> Result<(), String> {
        let Some(root) = self.root else {
            return if self.slots.iter().any(|s| s.is_some()) {
                Err("empty root, but live nodes exist".into())
            } else {
                Ok(())
            };
        };
        if self.slot_opt(root).map(|s| s.parent.is_some()).unwrap_or(true) {
            return Err("root is dead or has a parent".into());
        }
        let mut seen = vec![false; self.slots.len()];
        let mut leaves = std::collections::HashSet::new();
        let mut stack = vec![root];
        while let Some(i) = stack.pop() {
            let Some(s) = self.slot_opt(i) else {
                return Err(format!("link to dead node {i}"));
            };
            if seen[i] {
                return Err(format!("cycle through node {i}"));
            }
            seen[i] = true;
            match &s.node {
                Node::Leaf(w) => {
                    if !leaves.insert(*w) {
                        return Err(format!("window {w} is in the tree twice"));
                    }
                }
                Node::Split { a, b, ratio, .. } => {
                    if !(0.0..=1.0).contains(ratio) {
                        return Err("ratio out of range".into());
                    }
                    for c in [*a, *b] {
                        match self.slot_opt(c) {
                            Some(cs) if cs.parent == Some(i) => stack.push(c),
                            Some(_) => return Err(format!("node {c} has the wrong parent")),
                            None => return Err(format!("child {c} is dead")),
                        }
                    }
                }
            }
        }
        let live = self.slots.iter().filter(|s| s.is_some()).count();
        let reached = seen.iter().filter(|x| **x).count();
        if live != reached {
            return Err(format!("{} nodes detached from the tree", live - reached));
        }
        Ok(())
    }

    fn slot_opt(&self, i: usize) -> Option<&Slot> {
        self.slots.get(i).and_then(|s| s.as_ref())
    }

    /// Post-operation check: a broken tree is rebuilt from the window list.
    fn check_or_repair(&mut self, ratio: f32) {
        if let Err(e) = self.validate() {
            crate::log::error(format!("tree is broken ({e}), rebuilding"));
            let wins: Vec<WinId> = self
                .slots
                .iter()
                .filter_map(|s| match s {
                    Some(Slot { node: Node::Leaf(w), .. }) => Some(*w),
                    _ => None,
                })
                .collect();
            *self = Tree::new();
            let area = Rect::new(0, 0, 1920, 1080);
            let mut seen = std::collections::HashSet::new();
            for w in wins {
                if seen.insert(w) {
                    self.insert(w, None, area, ratio);
                }
            }
        }
    }
}

/// Minimum window sizes (width, height), learned from a window refusing to shrink.
pub type Mins = std::collections::HashMap<WinId, (i32, i32)>;

/// Split that honours the minimum sizes of both sides (`min_a`, `min_b` along the split axis).
fn split_rect_min(r: Rect, split: Split, ratio: f32, gap: i32, min_a: i32, min_b: i32) -> (Rect, Rect) {
    if min_a == 0 && min_b == 0 {
        return split_rect(r, split, ratio, gap);
    }
    let len = if split == Split::Horizontal { r.w } else { r.h };
    let total = (len - gap).max(2);
    let mut a = ((total as f32) * ratio).round() as i32;
    if min_a + min_b <= total {
        a = a.clamp(min_a, total - min_b);
    } else {
        // does not fit at all: the side whose minimum is smaller gets it, the other overlaps
        // its neighbour a little (sharing by the minimums squeezed a small window to a line)
        a = if min_a > min_b { total - min_b } else { min_a };
    }
    // no side ever gets thinner than a manual resize allows (10%, Hyprland: 5%),
    // whatever the minimums say
    let floor = total / 10;
    a = a.clamp(floor, total - floor);
    let ratio = a as f32 / total as f32;
    split_rect(r, split, ratio, gap)
}

fn split_rect(r: Rect, split: Split, ratio: f32, gap: i32) -> (Rect, Rect) {
    match split {
        Split::Horizontal => {
            let total = (r.w - gap).max(2);
            let wa = ((total as f32) * ratio).round() as i32;
            (Rect::new(r.x, r.y, wa, r.h), Rect::new(r.x + wa + gap, r.y, total - wa, r.h))
        }
        Split::Vertical => {
            let total = (r.h - gap).max(2);
            let ha = ((total as f32) * ratio).round() as i32;
            (Rect::new(r.x, r.y, r.w, ha), Rect::new(r.x, r.y + ha + gap, r.w, total - ha))
        }
    }
}

/// Nearest rectangle in direction `dir` from `from` (geometric, across monitors too).
/// Candidates that overlap on the perpendicular axis are preferred.
pub fn neighbor<T: Copy>(from: Rect, dir: Dir, candidates: &[(T, Rect)]) -> Option<T> {
    let (fx, fy) = from.center();
    let mut best: Option<(T, i64)> = None;
    for (id, r) in candidates {
        let (cx, cy) = r.center();
        let ahead = match dir {
            Dir::Left => r.x + r.w <= from.x + 2 && cx < fx,
            Dir::Right => r.x >= from.x + from.w - 2 && cx > fx,
            Dir::Up => r.y + r.h <= from.y + 2 && cy < fy,
            Dir::Down => r.y >= from.y + from.h - 2 && cy > fy,
        };
        if !ahead {
            continue;
        }
        let overlap = match dir {
            Dir::Left | Dir::Right => overlap_1d(from.y, from.y + from.h, r.y, r.y + r.h),
            Dir::Up | Dir::Down => overlap_1d(from.x, from.x + from.w, r.x, r.x + r.w),
        };
        let (primary, secondary) = match dir {
            Dir::Left | Dir::Right => ((cx - fx).abs() as i64, (cy - fy).abs() as i64),
            Dir::Up | Dir::Down => ((cy - fy).abs() as i64, (cx - fx).abs() as i64),
        };
        let penalty = if overlap > 0 { 0 } else { 1_000_000 };
        let score = penalty + primary * 4 + secondary;
        if best.map(|(_, s)| score < s).unwrap_or(true) {
            best = Some((*id, score));
        }
    }
    best.map(|(id, _)| id)
}

fn overlap_1d(a0: i32, a1: i32, b0: i32, b1: i32) -> i32 {
    (a1.min(b1) - a0.max(b0)).max(0)
}

/// Workspace layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayoutKind {
    /// Dwindle tree (as in Hyprland).
    #[default]
    Dwindle,
    /// Master window (or several) + a stack of the rest.
    Master,
}

impl LayoutKind {
    pub fn parse(s: &str) -> Option<LayoutKind> {
        match s.trim().to_lowercase().as_str() {
            "dwindle" => Some(LayoutKind::Dwindle),
            "master" => Some(LayoutKind::Master),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            LayoutKind::Dwindle => "dwindle",
            LayoutKind::Master => "master",
        }
    }
}

/// Where the master windows sit in the master layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    #[default]
    Left,
    Right,
    Top,
    Bottom,
}

/// Splits length `len` into `n` parts with `gap` gaps: (offset, length) of each.
/// The division remainder goes to the last part, so the total is exactly `len`.
fn spans(len: i32, n: usize, gap: i32) -> Vec<(i32, i32)> {
    if n == 0 {
        return vec![];
    }
    let n32 = n as i32;
    let total = (len - gap * (n32 - 1)).max(n32);
    let each = total / n32;
    let mut out = Vec::with_capacity(n);
    let mut pos = 0;
    for i in 0..n32 {
        let l = if i == n32 - 1 { total - each * (n32 - 1) } else { each };
        out.push((pos, l));
        pos += l + gap;
    }
    out
}

/// Master layout: the first `count` windows are masters (fraction `ratio` of the area on the `side` side),
/// the rest form a stack next to them. Masters share their part equally, and so do stack windows.
/// With no more than `count` windows they simply share the whole area.
pub fn master_layout(wins: &[WinId], area: Rect, gap: i32, ratio: f32, count: usize, side: Side) -> Vec<(WinId, Rect)> {
    let n = wins.len();
    if n == 0 {
        return vec![];
    }
    let m = count.max(1).min(n);
    let horizontal = matches!(side, Side::Left | Side::Right);
    // along the stack axis (perpendicular to the master | stack border)
    let stack_axis = |r: Rect, k: usize| -> Vec<Rect> {
        if horizontal {
            spans(r.h, k, gap).into_iter().map(|(o, l)| Rect::new(r.x, r.y + o, r.w, l)).collect()
        } else {
            spans(r.w, k, gap).into_iter().map(|(o, l)| Rect::new(r.x + o, r.y, l, r.h)).collect()
        }
    };
    if m == n {
        return wins.iter().copied().zip(stack_axis(area, n)).collect();
    }
    let ratio = ratio.clamp(0.1, 0.9);
    let (ma, sa) = {
        let split = if horizontal { Split::Horizontal } else { Split::Vertical };
        let first = matches!(side, Side::Left | Side::Top);
        let r = if first { ratio } else { 1.0 - ratio };
        let (a, b) = split_rect(area, split, r, gap);
        if first { (a, b) } else { (b, a) }
    };
    let mut out: Vec<(WinId, Rect)> = wins[..m].iter().copied().zip(stack_axis(ma, m)).collect();
    out.extend(wins[m..].iter().copied().zip(stack_axis(sa, n - m)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect { x: 0, y: 0, w: 2000, h: 1000 };

    fn tree_of(n: isize) -> Tree {
        let mut t = Tree::new();
        let mut last = None;
        for w in 1..=n {
            t.insert(w, last, AREA, 0.5);
            last = Some(w);
            t.validate().unwrap();
        }
        t
    }

    #[test]
    fn first_window_takes_all() {
        let t = tree_of(1);
        assert_eq!(t.layout(AREA, 10), vec![(1, AREA)]);
    }

    #[test]
    fn dwindle_splits_longer_side() {
        let t = tree_of(3);
        let l = t.layout(AREA, 0);
        // 1 on the left, 2 and 3 stacked on the right
        assert_eq!(l[0], (1, Rect::new(0, 0, 1000, 1000)));
        assert_eq!(l[1], (2, Rect::new(1000, 0, 1000, 500)));
        assert_eq!(l[2], (3, Rect::new(1000, 500, 1000, 500)));
    }

    #[test]
    fn gaps_between_windows() {
        let t = tree_of(2);
        let l = t.layout(AREA, 10);
        assert_eq!(l[0].1.x + l[0].1.w + 10, l[1].1.x);
        assert_eq!(l[1].1.x + l[1].1.w, 2000);
    }

    #[test]
    fn remove_promotes_sibling() {
        let mut t = tree_of(3);
        assert!(t.remove(2));
        t.validate().unwrap();
        let l = t.layout(AREA, 0);
        assert_eq!(l, vec![(1, Rect::new(0, 0, 1000, 1000)), (3, Rect::new(1000, 0, 1000, 1000))]);
        assert!(t.remove(1));
        assert!(t.remove(3));
        assert!(t.is_empty());
        t.validate().unwrap();
        assert!(!t.remove(42));
    }

    #[test]
    fn slots_are_reused() {
        let mut t = Tree::new();
        for round in 0..100 {
            for w in 1..=5 {
                t.insert(w, Some(w - 1), AREA, 0.5);
            }
            for w in [3, 1, 5, 2, 4] {
                assert!(t.remove(w), "round {round}");
                t.validate().unwrap();
            }
        }
        assert!(t.slots.len() <= 9, "arena does not grow: {}", t.slots.len());
    }

    #[test]
    fn swap_and_replace() {
        let mut t = tree_of(2);
        t.swap(1, 2);
        assert_eq!(t.leaves(), vec![2, 1]);
        assert!(t.replace(1, 9));
        assert_eq!(t.leaves(), vec![2, 9]);
        t.validate().unwrap();
    }

    #[test]
    fn resize_moves_edge() {
        let mut t = tree_of(2);
        assert!(t.resize(1, Dir::Right, 0.1));
        let l = t.layout(AREA, 0);
        assert_eq!(l[0].1.w, 1200);
        assert!(t.resize(2, Dir::Right, 0.1)); // wider for the right one = border moves left
        let l = t.layout(AREA, 0);
        assert_eq!(l[0].1.w, 1000);
        assert!(!t.resize(1, Dir::Down, 0.1)); // no vertical splits
        for _ in 0..50 {
            t.resize(1, Dir::Right, 0.1);
        }
        let l = t.layout(AREA, 0);
        assert_eq!(l[0].1.w, 1800); // capped at 0.9
    }

    #[test]
    fn toggle_split_flips() {
        let mut t = tree_of(2);
        t.toggle_split(2);
        let l = t.layout(AREA, 0);
        assert_eq!(l[0].1, Rect::new(0, 0, 2000, 500));
    }

    #[test]
    fn repair_rebuilds_broken_tree() {
        let mut t = tree_of(3);
        // break a parent link by hand
        let leaf = t.find_leaf(3).unwrap();
        t.slot_mut(leaf).parent = None;
        assert!(t.validate().is_err());
        t.check_or_repair(0.5);
        t.validate().unwrap();
        let mut l = t.leaves();
        l.sort();
        assert_eq!(l, vec![1, 2, 3]);
    }

    #[test]
    fn min_sizes_shift_the_border() {
        // 1 | (2 / (3 | 4)); window 4 needs 700 px instead of 500
        let t = tree_of(4);
        let mut mins = Mins::new();
        mins.insert(4, (700, 0));
        let l = t.layout_with(AREA, 0, &mins);
        assert_eq!(l[3], (4, Rect::new(1300, 500, 700, 500)));
        assert_eq!(l[2].1.w, 300);
        // 3 and 4 together need 1300: the main border shifts, window 1 gets narrower
        mins.insert(3, (600, 0));
        let l = t.layout_with(AREA, 0, &mins);
        assert_eq!((l[0].1.w, l[2].1.w, l[3].1.w), (700, 600, 700));
        // does not fit at all (1500 + 1300 > 2000): the right side keeps what it needs, window 1
        // gets the rest and overlaps a little
        mins.insert(1, (1500, 0));
        let l = t.layout_with(AREA, 0, &mins);
        assert_eq!(l[0].1.w + l[2].1.w + l[3].1.w, 2000);
        assert_eq!(l[0].1.w, 700);
        // the left window's (1) minimum shifts the main border
        let mut mins = Mins::new();
        mins.insert(1, (1400, 0));
        let l = t.layout_with(AREA, 0, &mins);
        assert_eq!(l[0].1.w, 1400);
    }

    #[test]
    fn a_huge_minimum_does_not_squeeze_the_neighbour_to_a_line() {
        // a window claims nearly the whole height (as when caught mid-animation)
        // a tall area: the second window splits it top to bottom
        let area = Rect::new(0, 0, 1000, 1400);
        let mut t = Tree::new();
        t.insert(1, None, area, 0.5);
        t.insert(2, Some(1), area, 0.5);
        let mut mins = Mins::new();
        mins.insert(1, (0, 1375));
        mins.insert(2, (0, 14));
        let l = t.layout_with(area, 0, &mins);
        assert!(l[1].1.h >= 1400 / 10, "{:?}", l);
        assert!(l[0].1.h + l[1].1.h <= 1400);
    }

    #[test]
    fn reorient_follows_monitor_shape() {
        let mut t = tree_of(3);
        let tall = Rect::new(0, 0, 1200, 2000);
        t.reorient(tall, 0);
        let l = t.layout(tall, 0);
        // on a portrait monitor: 1 on top, 2 and 3 side by side below
        assert_eq!(l[0].1, Rect::new(0, 0, 1200, 1000));
        assert_eq!(l[1].1, Rect::new(0, 1000, 600, 1000));
        // a direction pinned with Alt+V does not change
        t.toggle_split(2);
        t.reorient(tall, 0);
        let l = t.layout(tall, 0);
        assert_eq!(l[1].1, Rect::new(0, 1000, 1200, 500));
    }

    #[test]
    fn master_layout_left_and_stack() {
        assert!(master_layout(&[], AREA, 10, 0.5, 1, Side::Left).is_empty());
        // one window: the whole area
        assert_eq!(master_layout(&[1], AREA, 10, 0.6, 1, Side::Left), vec![(1, AREA)]);
        // master on the left 60%, stack on the right in two rows
        let l = master_layout(&[1, 2, 3], AREA, 10, 0.6, 1, Side::Left);
        assert_eq!(l[0], (1, Rect::new(0, 0, 1194, 1000)));
        assert_eq!(l[1], (2, Rect::new(1204, 0, 796, 495)));
        assert_eq!(l[2], (3, Rect::new(1204, 505, 796, 495)));
        // no overlaps and within the area
        for (i, (_, a)) in l.iter().enumerate() {
            assert!(a.x >= 0 && a.y >= 0 && a.right() <= 2000 && a.bottom() <= 1000);
            for (_, b) in &l[i + 1..] {
                assert_eq!(a.area_overlap(b), 0);
            }
        }
    }

    #[test]
    fn master_layout_sides_and_count() {
        let l = master_layout(&[1, 2], AREA, 0, 0.5, 1, Side::Right);
        assert_eq!(l[0], (1, Rect::new(1000, 0, 1000, 1000)));
        assert_eq!(l[1], (2, Rect::new(0, 0, 1000, 1000)));
        let l = master_layout(&[1, 2], AREA, 0, 0.25, 1, Side::Top);
        assert_eq!(l[0], (1, Rect::new(0, 0, 2000, 250)));
        assert_eq!(l[1], (2, Rect::new(0, 250, 2000, 750)));
        let l = master_layout(&[1, 2], AREA, 0, 0.25, 1, Side::Bottom);
        assert_eq!(l[0], (1, Rect::new(0, 750, 2000, 250)));
        // two masters: split the left part in half by height
        let l = master_layout(&[1, 2, 3], AREA, 0, 0.5, 2, Side::Left);
        assert_eq!(l[0].1, Rect::new(0, 0, 1000, 500));
        assert_eq!(l[1].1, Rect::new(0, 500, 1000, 500));
        assert_eq!(l[2].1, Rect::new(1000, 0, 1000, 1000));
        // more masters than windows: they all share the area
        let l = master_layout(&[1, 2], AREA, 0, 0.5, 5, Side::Left);
        assert_eq!(l[1].1, Rect::new(0, 500, 2000, 500));
        // the division remainder goes to the last one
        assert_eq!(spans(100, 3, 0), vec![(0, 33), (33, 33), (66, 34)]);
        assert_eq!(LayoutKind::parse("Master"), Some(LayoutKind::Master));
        assert_eq!(LayoutKind::parse("grid"), None);
    }

    #[test]
    fn neighbor_prefers_overlap() {
        let c = [
            (1, Rect::new(0, 0, 100, 100)),
            (2, Rect::new(100, 0, 100, 50)),
            (3, Rect::new(100, 50, 100, 50)),
            (4, Rect::new(-500, 900, 100, 100)), // other monitor, no overlap
        ];
        assert_eq!(neighbor(c[0].1, Dir::Right, &c), Some(2));
        assert_eq!(neighbor(c[2].1, Dir::Left, &c), Some(1));
        assert_eq!(neighbor(c[1].1, Dir::Down, &c), Some(3));
        assert_eq!(neighbor(c[0].1, Dir::Left, &c), Some(4));
        assert_eq!(neighbor(c[0].1, Dir::Up, &c), None);
    }
}
