//! Window groups: several windows share one tile, a strip of tabs above it picks the visible one.
//! Pure bookkeeping without Win32, covered by tests. The core (`wm.rs`) keeps two promises on top of it:
//! only the active tab is in the layout tree, and the other tabs are cloaked.

use std::collections::HashMap;

use crate::geom::Rect;
use crate::layout::{Mins, WinId};

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub id: u32,
    /// Left to right. Empty only while every member is minimized.
    pub tabs: Vec<WinId>,
    active: usize,
    /// Minimized members and the place their tab had: they return to it when restored.
    away: Vec<(WinId, usize)>,
}

impl Group {
    pub fn active(&self) -> Option<WinId> {
        self.tabs.get(self.active).copied()
    }

    /// Every member, minimized ones too.
    pub fn members(&self) -> Vec<WinId> {
        self.tabs.iter().copied().chain(self.away.iter().map(|(w, _)| *w)).collect()
    }

    /// Takes a tab out; returns the new active tab if the active one left.
    fn take(&mut self, i: usize) -> Option<WinId> {
        self.tabs.remove(i);
        if i > self.active {
            return None;
        }
        if i < self.active {
            self.active -= 1;
            return None;
        }
        // the active tab left: its right neighbour takes over, at the end the left one
        self.active = i.min(self.tabs.len().saturating_sub(1));
        self.active()
    }
}

/// What a restored window finds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Return {
    /// It was not in a group (or the group is gone): an ordinary tile.
    Alone,
    /// The whole group was minimized: it is the first tab again and needs a tile.
    First,
    /// It is a background tab of a group that is on screen.
    Tab,
}

#[derive(Debug, Default)]
pub struct Groups {
    list: Vec<Group>,
    last_id: u32,
    /// Windows taken out of a group by the user, and a tab each of them left behind.
    parted: HashMap<WinId, WinId>,
}

impl Groups {
    pub fn iter(&self) -> impl Iterator<Item = &Group> {
        self.list.iter()
    }

    pub fn exists(&self, id: u32) -> bool {
        self.list.iter().any(|g| g.id == id)
    }

    /// The group `w` is a tab of (a minimized member is not a tab).
    pub fn of(&self, w: WinId) -> Option<&Group> {
        self.list.iter().find(|g| g.tabs.contains(&w))
    }

    fn index(&self, w: WinId) -> Option<(usize, usize)> {
        self.list.iter().enumerate().find_map(|(g, x)| x.tabs.iter().position(|t| *t == w).map(|t| (g, t)))
    }

    /// A tab that is not the visible one.
    pub fn is_hidden(&self, w: WinId) -> bool {
        self.of(w).is_some_and(|g| g.active() != Some(w))
    }

    /// A group of one window; other windows join it. Nothing happens if it already has a group.
    pub fn create(&mut self, w: WinId) {
        if self.of(w).is_none() {
            self.last_id += 1;
            self.list.push(Group { id: self.last_id, tabs: vec![w], active: 0, away: vec![] });
        }
    }

    /// `w` becomes a background tab right after the active one of `member`'s group.
    pub fn join(&mut self, member: WinId, w: WinId) -> bool {
        if self.of(w).is_some() {
            return false;
        }
        let Some((g, _)) = self.index(member) else { return false };
        let g = &mut self.list[g];
        g.tabs.insert(g.active + 1, w);
        true
    }

    /// Makes a hidden tab the active one; returns the tab that was active.
    /// None: nothing to do (no group, or it is the active tab already).
    pub fn activate(&mut self, w: WinId) -> Option<WinId> {
        let (g, t) = self.index(w)?;
        let g = &mut self.list[g];
        let old = g.active()?;
        if old == w {
            return None;
        }
        g.active = t;
        Some(old)
    }

    /// `w` leaves its group (closed, floating, moved elsewhere), minimized or not.
    /// Returns the tab that takes its place if it was the active one.
    /// A group left with a single window dissolves unless `keep_last`.
    pub fn leave(&mut self, w: WinId, keep_last: bool) -> Option<WinId> {
        let (g, next) = match self.index(w) {
            Some((g, t)) => (g, self.list[g].take(t)),
            None => {
                let g = self.list.iter().position(|g| g.away.iter().any(|(a, _)| *a == w))?;
                self.list[g].away.retain(|(a, _)| *a != w);
                (g, None)
            }
        };
        let left = self.list[g].tabs.len() + self.list[g].away.len();
        if left == 0 || (left == 1 && !keep_last) {
            self.list.remove(g);
        }
        next
    }

    /// Like `leave`, by the user's own choice: `parted_from` remembers the way back.
    pub fn part(&mut self, w: WinId, keep_last: bool) -> Option<WinId> {
        let stays = self.of(w).and_then(|g| g.tabs.iter().copied().find(|t| *t != w));
        let next = self.leave(w, keep_last);
        // the active tab is the best company: it is the one on screen
        if let Some(s) = next.or_else(|| stays.and_then(|s| self.of(s)?.active())).or(stays) {
            self.parted.insert(w, s);
            if self.of(s).is_none() {
                // both are tiles now: either may bring them together
                self.parted.insert(s, w);
            }
        }
        next
    }

    /// The window `w` was in a group with before it was taken out.
    pub fn parted_from(&self, w: WinId) -> Option<WinId> {
        self.parted.get(&w).copied()
    }

    /// `w` is closed: Windows may give its handle to another window.
    pub fn forget(&mut self, w: WinId) {
        self.parted.retain(|a, b| *a != w && *b != w);
    }

    /// `w` is minimized: its tab disappears, the group remembers it.
    /// Returns the tab that takes its place if it was the active one.
    pub fn minimize(&mut self, w: WinId) -> Option<WinId> {
        let (g, t) = self.index(w)?;
        let g = &mut self.list[g];
        g.away.push((w, t));
        g.take(t)
    }

    /// `w` is restored from minimized.
    pub fn restore(&mut self, w: WinId) -> Return {
        let Some(g) = self.list.iter_mut().find(|g| g.away.iter().any(|(a, _)| *a == w)) else { return Return::Alone };
        let i = g.away.iter().position(|(a, _)| *a == w).expect("just found");
        let (_, at) = g.away.remove(i);
        let at = at.min(g.tabs.len());
        g.tabs.insert(at, w);
        if g.tabs.len() == 1 {
            g.active = 0;
            return Return::First;
        }
        if at <= g.active {
            g.active += 1;
        }
        Return::Tab
    }

    /// Removes the group of `w`; returns the tabs it had, left to right.
    pub fn dissolve(&mut self, w: WinId) -> Vec<WinId> {
        match self.index(w) {
            Some((g, _)) => self.list.remove(g).tabs,
            None => vec![],
        }
    }

    /// The tab `step` places from the active one, wrapping around.
    pub fn step(&self, w: WinId, step: isize) -> Option<WinId> {
        let g = self.of(w)?;
        let n = g.tabs.len() as isize;
        g.tabs.get((g.active as isize + step).rem_euclid(n) as usize).copied()
    }
}

/// Splits a cell: the strip of tabs on top, the window under it. A strip that would take
/// more than a third of the cell is left out (None).
pub fn split_cell(cell: Rect, height: i32, gap: i32) -> (Option<Rect>, Rect) {
    let take = height + gap;
    if height <= 0 || take > cell.h / 3 {
        return (None, cell);
    }
    (Some(Rect::new(cell.x, cell.y, cell.w, height)), Rect::new(cell.x, cell.y + take, cell.w, cell.h - take))
}

/// Minimum sizes for the layout: the cell of a group must hold its largest tab and the strip,
/// so that switching tabs does not move the neighbours.
pub fn cell_mins(mins: &Mins, groups: &Groups, strip: i32) -> Mins {
    let mut out = mins.clone();
    for g in groups.iter() {
        let Some(active) = g.active() else { continue };
        let known: Vec<(i32, i32)> = g.tabs.iter().filter_map(|t| mins.get(t).copied()).collect();
        if let (Some(w), Some(h)) = (known.iter().map(|m| m.0).max(), known.iter().map(|m| m.1).max()) {
            out.insert(active, (w, h + strip));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A group of `tabs` in this order; the first one is active.
    fn group(tabs: &[WinId]) -> Groups {
        let mut g = Groups::default();
        g.create(tabs[0]);
        for t in tabs[1..].iter().rev() {
            assert!(g.join(tabs[0], *t));
        }
        g
    }

    fn tabs(g: &Groups, w: WinId) -> Vec<WinId> {
        g.of(w).map(|g| g.tabs.clone()).unwrap_or_default()
    }

    #[test]
    fn join_puts_the_tab_after_the_active_one() {
        let mut g = group(&[1, 2]);
        assert!(g.join(2, 3));
        assert_eq!(tabs(&g, 1), [1, 3, 2]);
        assert!(!g.is_hidden(1) && g.is_hidden(2) && g.is_hidden(3));
        // twice, or into a group that is not there: refused
        assert!(!g.join(1, 3));
        assert!(!g.join(9, 4));
        assert!(!g.is_hidden(4));
    }

    #[test]
    fn activate_and_step() {
        let mut g = group(&[1, 2, 3]);
        assert_eq!(g.step(1, 1), Some(2));
        assert_eq!(g.step(1, -1), Some(3));
        assert_eq!(g.activate(3), Some(1));
        assert_eq!(g.activate(3), None);
        assert_eq!(g.activate(7), None);
        assert_eq!(g.step(1, 1), Some(1));
        assert_eq!(g.step(7, 1), None);
    }

    #[test]
    fn the_neighbour_takes_over() {
        let mut g = group(&[1, 2, 3, 4]);
        g.activate(2);
        // a hidden tab leaves: the active one stays
        assert_eq!(g.leave(1, false), None);
        assert_eq!(g.of(2).unwrap().active(), Some(2));
        assert_eq!(g.leave(2, false), Some(3));
        g.activate(4);
        // the last one in the row: the left neighbour
        assert_eq!(g.leave(4, true), Some(3));
        assert_eq!(tabs(&g, 3), [3]);
    }

    #[test]
    fn a_single_tab_dissolves_unless_kept() {
        let mut g = group(&[1, 2]);
        assert_eq!(g.leave(1, false), Some(2));
        assert!(g.of(2).is_none());
        let mut g = group(&[1, 2]);
        assert_eq!(g.leave(1, true), Some(2));
        assert_eq!(tabs(&g, 2), [2]);
        assert_eq!(g.leave(2, true), None);
        assert_eq!(g.iter().count(), 0);
    }

    #[test]
    fn minimized_tabs_come_back_to_their_place() {
        let mut g = group(&[1, 2, 3]);
        assert_eq!(g.minimize(1), Some(2));
        assert!(!g.is_hidden(1));
        assert_eq!(g.of(2).unwrap().members(), [2, 3, 1]);
        assert_eq!(g.restore(1), Return::Tab);
        assert_eq!(tabs(&g, 2), [1, 2, 3]);
        assert_eq!(g.of(2).unwrap().active(), Some(2));
        // everything minimized: the first one back needs a tile, the rest are tabs again
        for w in [2, 1, 3] {
            g.minimize(w);
        }
        assert_eq!(g.iter().next().unwrap().active(), None);
        assert_eq!(g.restore(3), Return::First);
        assert_eq!(g.restore(1), Return::Tab);
        assert_eq!(g.of(1).unwrap().active(), Some(3));
        // closed while minimized: forgotten
        assert_eq!(g.leave(2, false), None);
        assert_eq!(g.restore(2), Return::Alone);
        assert_eq!(tabs(&g, 1), [1, 3]);
        assert_eq!(g.restore(50), Return::Alone);
    }

    #[test]
    fn a_parted_window_knows_the_way_back() {
        // a pair: both are tiles now, and both remember
        let mut g = group(&[1, 2]);
        assert_eq!(g.part(1, false), Some(2));
        assert_eq!((g.parted_from(1), g.parted_from(2)), (Some(2), Some(1)));
        // three: the group stays, only the window outside needs to remember
        let mut g = group(&[1, 2, 3]);
        g.activate(2);
        assert_eq!(g.part(1, false), None);
        assert_eq!((g.parted_from(1), g.parted_from(2)), (Some(2), None));
        g.forget(2);
        assert_eq!(g.parted_from(1), None);
        // closed or moved away: that is not parting
        let mut g = group(&[1, 2]);
        g.leave(1, false);
        assert_eq!((g.parted_from(1), g.parted_from(2)), (None, None));
    }

    #[test]
    fn a_minimized_member_keeps_the_group() {
        let mut g = group(&[1, 2, 3]);
        g.minimize(3);
        assert_eq!(g.leave(1, false), Some(2));
        assert!(g.of(2).is_some());
        assert_eq!(g.leave(3, false), None);
        assert!(g.of(2).is_none());
    }

    #[test]
    fn dissolve_returns_the_tabs_in_order() {
        let mut g = group(&[1, 2, 3]);
        g.activate(2);
        assert_eq!(g.dissolve(2), [1, 2, 3]);
        assert!(g.of(1).is_none());
        assert_eq!(g.dissolve(1), Vec::<WinId>::new());
        g.create(1);
        g.create(1);
        assert_eq!(g.iter().count(), 1);
    }

    #[test]
    fn strip_and_minimum_sizes() {
        let cell = Rect::new(10, 20, 800, 600);
        assert_eq!(split_cell(cell, 26, 4), (Some(Rect::new(10, 20, 800, 26)), Rect::new(10, 50, 800, 570)));
        assert_eq!(split_cell(cell, 0, 4), (None, cell));
        let low = Rect::new(0, 0, 800, 60);
        assert_eq!(split_cell(low, 26, 4), (None, low));

        let g = group(&[1, 2, 3]);
        let mins: Mins = [(2, (500, 300)), (3, (400, 350)), (9, (100, 100))].into();
        let out = cell_mins(&mins, &g, 30);
        assert_eq!(out[&1], (500, 380));
        assert_eq!(out[&9], (100, 100));
    }
}
