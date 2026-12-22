//! Commands for scripts and submaps: submap, focus-window, move-to-monitor, exec-shell, notify, group,
//! plus tessel-msg replies (Request::Call → Event::Reply after the state update).

use std::cell::RefCell;
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::Wm;
use crate::config::{Command, GroupCmd, MonTarget, WinTarget, parse_command};
use crate::hooks::{self, HookEvent};
use crate::layout::{self, Dir};
use crate::msg::{self, Msg};
use crate::{hook, ipc, log, win};

/// tessel-msg reply: (client, id, result).
type Reply = (u64, u64, Result<(), String>);

thread_local! {
    /// Replies are sent after the state broadcast, so the next `tessel-msg state` already sees the result.
    static REPLIES: RefCell<Vec<Reply>> = const { RefCell::new(Vec::new()) };
}

/// Commands handled by this module.
fn is_script(c: &Command) -> bool {
    matches!(
        c,
        Command::Submap(_)
            | Command::FocusWindow(_)
            | Command::MoveToMonitor(_)
            | Command::ExecShell(_)
            | Command::Notify(_)
            | Command::Group(_)
    )
}

/// Normalized exe name: lowercase, with `.exe`.
fn exe_key(s: &str) -> String {
    let s = s.trim().to_lowercase();
    if s.ends_with(".exe") { s } else { format!("{s}.exe") }
}

/// The window after `cur` in the list (wrapping around); if `cur` is absent, the first one.
fn next_after(list: &[isize], cur: isize) -> Option<isize> {
    let i = list.iter().position(|h| *h == cur).map(|i| (i + 1) % list.len()).unwrap_or(0);
    list.get(i).copied()
}

impl Wm {
    /// Runs a script command. The error is the text for tessel-msg and the log.
    pub(super) fn script_command(&mut self, c: Command) -> Result<(), String> {
        match c {
            Command::Submap(name) => {
                if hook::enter_submap(name.as_deref())? {
                    if let Some(t) = name.as_ref().map(|n| self.submap_timeout(n)).filter(|t| !t.is_zero()) {
                        self.submap_gen += 1;
                        msg::send_later(t, Msg::SubmapIdle(self.submap_gen));
                    }
                    hooks::emit(&self.cfg.hooks, HookEvent::Submap(name));
                }
                Ok(())
            }
            Command::FocusWindow(t) => self.cmd_focus_window(t),
            Command::MoveToMonitor(t) => self.cmd_move_to_monitor(t),
            Command::ExecShell(cmd) => {
                hooks::exec_shell(cmd);
                Ok(())
            }
            Command::Notify(text) => {
                let m = self.mons.get(self.focused_mon).ok_or("no monitors")?;
                log::info(format!("notify: {text}"));
                crate::notify::show(&text, m.info.rect, m.info.dpi);
                Ok(())
            }
            Command::Group(g) => self.cmd_group(g),
            other => {
                self.command(other);
                Ok(())
            }
        }
    }

    fn cmd_focus_window(&mut self, t: WinTarget) -> Result<(), String> {
        let h = match t {
            WinTarget::Hwnd(h) => {
                if !win::exists(h) {
                    return Err(format!("no window {h} ({h:#x})"));
                }
                h
            }
            WinTarget::Exe(name) => {
                let want = exe_key(&name);
                let mut list: Vec<isize> =
                    self.wins.iter().filter(|(_, w)| w.exe.to_lowercase() == want).map(|(h, _)| *h).collect();
                list.extend(
                    self.scratch.iter().copied().filter(|h| win::exe_of_pid(win::pid(*h)).to_lowercase() == want),
                );
                list.sort();
                next_after(&list, win::foreground()).ok_or_else(|| format!("no windows of {want}"))?
            }
        };
        self.cmd_focus_hwnd(h);
        Ok(())
    }

    fn cmd_move_to_monitor(&mut self, t: MonTarget) -> Result<(), String> {
        let c = self.focused_window().ok_or("no managed window is focused")?;
        let dest = match t {
            MonTarget::Index(n) if n >= 1 && n <= self.mons.len() => n - 1,
            MonTarget::Index(n) => return Err(format!("no monitor {n} (have {})", self.mons.len())),
            MonTarget::Dir(d) => {
                self.monitor_in_dir(self.origin_rect(Some(c)), d).ok_or("no monitor in that direction")?
            }
        };
        let ws = self.mons[dest].ws;
        if self.wins[&c].ws != ws {
            log::info(format!("window {c:#x} → monitor {} (workspace {})", dest + 1, ws + 1));
            self.move_to_ws(c, ws, None);
            self.focus_window(c, true);
        }
        Ok(())
    }

    fn submap_timeout(&self, name: &str) -> Duration {
        self.cfg.submap_opts.get(name).map(|o| o.timeout).unwrap_or_default()
    }

    /// `timeout` of a submap: leave it if none of its keys was pressed for that long.
    pub(super) fn on_submap_idle(&mut self, entry: u64) {
        let Some(name) = hook::active_submap().filter(|_| entry == self.submap_gen) else { return };
        let t = self.submap_timeout(&name);
        if t.is_zero() {
            return;
        }
        let idle = hook::submap_idle();
        if idle < t {
            // the timer may be a little early: never ask again at once
            msg::send_later((t - idle).max(Duration::from_millis(20)), Msg::SubmapIdle(entry));
        } else if let Err(e) = self.script_command(Command::Submap(None)) {
            log::warn(e);
        }
    }

    /// The banner that says which submap is active: its keys do not do what they usually do.
    /// Not over a game or on pause, when they go to the program.
    pub(super) fn update_mode_note(&mut self) {
        let off = hook::GAME.load(Ordering::Relaxed) || hook::PAUSED.load(Ordering::Relaxed);
        let mon = self.mons.get(self.focused_mon).map(|m| (m.info.rect, m.info.dpi));
        let want = hook::active_submap()
            .filter(|n| !off && self.cfg.submap_opts.get(n).is_none_or(|o| o.show))
            .zip(mon)
            .map(|(n, m)| (if hook::esc_leaves_submap() { format!("{n} mode  ·  Esc to leave") } else { format!("{n} mode") }, m));
        let now = want.as_ref().map(|(t, (r, _))| (t.clone(), *r));
        if now == self.mode_note {
            return;
        }
        match want {
            Some((text, (rect, dpi))) => crate::notify::pin(&text, rect, dpi),
            None => crate::notify::unpin(),
        }
        self.mode_note = now;
    }

    fn cmd_group(&mut self, g: GroupCmd) -> Result<(), String> {
        let c = self.focused_window().ok_or("no managed window is focused")?;
        const NONE: &str = "the focused window is not in a group";
        match g {
            GroupCmd::Toggle if self.groups.of(c).is_some() => {
                self.ungroup(c);
                Ok(())
            }
            GroupCmd::Toggle => {
                self.tiled(c)?;
                self.groups.create(c);
                self.dirty.insert(self.wins[&c].ws);
                Ok(())
            }
            GroupCmd::Next | GroupCmd::Prev => {
                let t = self.groups.step(c, if g == GroupCmd::Next { 1 } else { -1 }).ok_or(NONE)?;
                self.focus_window(t, false);
                Ok(())
            }
            GroupCmd::Tab(n) => {
                let tabs = &self.groups.of(c).ok_or(NONE)?.tabs;
                let t = *tabs.get(n - 1).ok_or_else(|| format!("no tab {n} (the group has {})", tabs.len()))?;
                self.focus_window(t, false);
                Ok(())
            }
            GroupCmd::Into(d) => self.group_into(c, d),
            GroupCmd::InOut if self.groups.of(c).is_some() => self.cmd_group(GroupCmd::Out),
            GroupCmd::InOut => self.group_near(c),
            GroupCmd::Out => {
                if self.groups.of(c).ok_or(NONE)?.tabs.len() == 1 {
                    // nobody to leave behind: it keeps its tile
                    self.ungroup(c);
                    return Ok(());
                }
                let ws = self.wins[&c].ws;
                let next = self.groups.part(c, self.cfg.groups.keep_last);
                self.unlink(c, next);
                // unlink passed the focus to the tab that stays: the window goes next to it
                self.attach(c, ws, None);
                Ok(())
            }
        }
    }

    fn tiled(&self, h: isize) -> Result<(), String> {
        match self.wins.get(&h) {
            Some(w) if !w.floating => Ok(()),
            _ => Err("a floating window cannot be in a group".into()),
        }
    }

    /// Every tab becomes a tile again, side by side in the order of the tabs.
    fn ungroup(&mut self, h: isize) {
        let ws = self.wins[&h].ws;
        let Some(active) = self.groups.of(h).and_then(|g| g.active()) else { return };
        let tabs = self.groups.dissolve(h);
        let area = self.ws_monitor(ws).map(|m| self.tile_area(m)).unwrap_or_default();
        self.ws[ws].tree.replace(active, tabs[0]);
        for p in tabs.windows(2) {
            self.ws[ws].tree.insert(p[1], Some(p[0]), area, self.cfg.layout.split_ratio);
        }
        if self.is_visible_ws(ws) {
            let shown: Vec<isize> = tabs.into_iter().filter(|t| *t != active).collect();
            self.snap.extend(&shown);
            // to their places first, while they are still hidden
            self.apply_layout(ws, false);
            self.uncloak(&shown);
        }
        self.dirty.insert(ws);
    }

    /// The focused window goes back to the window it was taken away from, otherwise into the nearest
    /// group on its own workspace.
    fn group_near(&mut self, c: isize) -> Result<(), String> {
        self.tiled(c)?;
        let ws = self.wins[&c].ws;
        let back = self
            .groups
            .parted_from(c)
            .filter(|p| self.wins.get(p).is_some_and(|w| w.ws == ws && !w.floating && !w.minimized));
        if let Some(p) = back {
            self.groups.create(p);
            self.detach(c);
            self.join_group(c, p, true);
            self.focus_window(c, true);
            return Ok(());
        }
        let (x, y) = self.origin_rect(Some(c)).center();
        let near = self
            .groups
            .iter()
            .filter_map(|g| g.active())
            .filter(|a| self.wins.get(a).is_some_and(|w| w.ws == ws))
            .min_by_key(|a| {
                let (gx, gy) = self.targets.get(a).copied().unwrap_or_default().center();
                (gx - x).pow(2) as i64 + (gy - y).pow(2) as i64
            })
            .ok_or("no group on this workspace")?;
        self.detach(c);
        self.join_group(c, near, true);
        self.focus_window(c, true);
        Ok(())
    }

    /// The focused window becomes a tab of the neighbour's group; a neighbour without a group gets one.
    fn group_into(&mut self, c: isize, d: Dir) -> Result<(), String> {
        self.tiled(c)?;
        let from = self.origin_rect(Some(c));
        let cands: Vec<_> = self.visible_rects(true).into_iter().filter(|(h, _)| *h != c).collect();
        let n = layout::neighbor(from, d, &cands).ok_or("no tile in that direction")?;
        self.groups.create(n);
        self.detach(c);
        self.join_group(c, n, true);
        self.focus_window(c, true);
        Ok(())
    }

    /// Request::Call from tessel-msg: run it and store the reply.
    pub(super) fn on_call(&mut self, client: u64, id: u64, cmd: &str) {
        let r = match parse_command(cmd) {
            Ok(c) if is_script(&c) => {
                log::info(format!("command {c:?} (tessel-msg)"));
                self.script_command(c)
            }
            Ok(c) => {
                self.command(c);
                Ok(())
            }
            Err(e) => Err(e),
        };
        if let Err(e) = &r {
            log::warn(format!("tessel-msg: \"{cmd}\": {e}"));
        }
        REPLIES.with(|q| q.borrow_mut().push((client, id, r)));
    }

    /// Sends the pending replies (at the end of a batch, after the state broadcast).
    pub(super) fn send_replies(&mut self) {
        let all = REPLIES.with(|q| std::mem::take(&mut *q.borrow_mut()));
        for (client, id, r) in all {
            let (ok, error) = match r {
                Ok(()) => (true, None),
                Err(e) => (false, Some(e)),
            };
            ipc::send_to(client, &ipc::Event::Reply { id, ok, error });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exe_names() {
        assert_eq!(exe_key("Firefox"), "firefox.exe");
        assert_eq!(exe_key(" WT.EXE "), "wt.exe");
    }

    #[test]
    fn cycles_windows() {
        assert_eq!(next_after(&[1, 2, 3], 2), Some(3));
        assert_eq!(next_after(&[1, 2, 3], 3), Some(1));
        assert_eq!(next_after(&[1, 2, 3], 9), Some(1));
        assert_eq!(next_after(&[], 9), None);
    }
}
