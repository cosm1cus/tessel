//! Window manager state. Lives on one thread; all other threads only send `Msg`.
//! The handler drains the whole queue, updates the model, and lays out once at the end.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::cloak::Cloaker;
use crate::config::{Command, Config, FocusNew, Rule, RuleAction};
use crate::decor::{BorderMode, OpenStyle, WsStyle, dwm, overlay};
use crate::geom::Rect;
use crate::groups::{self, Groups, Return};
use crate::journal::Journal;
use crate::layout::{self, Dir, LayoutKind, Tree};
use crate::monitors::{self, MonitorInfo};
use crate::msg::{self, Msg};
use crate::hooks::{self, HookEvent};
use crate::{anim, hook, ipc, launch, log, taskbar, win};

/// Commands for scripts (tessel-msg, submaps): src/wm/script.rs.
mod script;

pub const WORKSPACES: usize = 9;

#[derive(Debug, Clone)]
pub struct Window {
    pub ws: usize,
    pub floating: bool,
    pub minimized: bool,
    pub exe: String,
    /// The rule that matched when the window was taken under management (updated on config reload).
    pub rule: Option<Rule>,
}

#[derive(Debug, Default)]
pub struct Workspace {
    pub tree: Tree,
    pub floating: Vec<isize>,
    pub focus: Option<isize>,
    pub fullscreen: Option<isize>,
    /// Layout chosen with the `layout` command (otherwise from the config).
    pub layout: Option<LayoutKind>,
    /// Master fraction and count changed by commands (otherwise from the config).
    pub master_ratio: Option<f32>,
    pub master_count: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct Monitor {
    pub info: MonitorInfo,
    pub ws: usize,
}

/// How long after a launch new windows still open on the monitor it started from.
const LAUNCH_WINDOW: Duration = Duration::from_secs(10);
/// How long the later windows of a launched app still follow it to its monitor (since its last window).
const LAUNCH_CHAIN: Duration = Duration::from_secs(60);
/// How often a window Explorer does not know yet is hidden again, and how many times (about 5 s).
const HIDE_RETRY: Duration = Duration::from_millis(60);
const HIDE_TRIES: u32 = 80;
/// How long the layout waits for a window to tell its minimum size (a busy app is skipped).
const MIN_ASK_MS: u32 = 50;

pub struct Wm {
    pub cfg: Config,
    pub wins: HashMap<isize, Window>,
    pub ws: Vec<Workspace>,
    pub mons: Vec<Monitor>,
    pub focused_mon: usize,
    prev_ws: Option<usize>,
    dirty: BTreeSet<usize>,
    cloaker: Cloaker,
    pub journal: Journal,
    our_pid: u32,
    elevated: bool,
    /// Minimum sizes of windows that do not shrink to their cell.
    mins: layout::Mins,
    /// Checks run for the current layout (bounded: a window that never settles stops them).
    verify_rounds: u8,
    /// Where we put each tiled window in the last layout.
    targets: HashMap<isize, Rect>,
    layout_gen: u64,
    /// How many times a "not ready yet" window has been checked.
    pending: HashMap<isize, u8>,
    /// Monitor (its stable `id`) -> workspace, to bring the same one back after reconnecting.
    mon_memory: HashMap<String, usize>,
    /// Workspace -> monitor (its stable `id`) it was last shown on: that is where it "lives".
    home: Vec<Option<String>>,
    /// Until this time passes, do not jump to the workspace of a window Windows activated by itself.
    suppress_follow_until: Instant,
    last_rehook: Instant,
    /// Monitor something was just launched from (hotkey, launcher, dock) and when:
    /// windows that appear soon after open there, even if focus moved meanwhile.
    launch_from: Option<(usize, Instant)>,
    /// Processes whose windows opened on a monitor because they were launched from it: their later
    /// windows (a splash, then the main window; a helper process) go there too. (pid, monitor, when)
    launched: Vec<(u32, usize, Instant)>,
    /// The real Explorer taskbar window: TaskbarCreated is broadcast by others too (our tray as well),
    /// so we restart only when this window has changed.
    explorer_tray: isize,
    /// Shell process (bar/dock/launcher): it is allowed to take focus.
    shell_pid: u32,
    /// Last state broadcast to the shell.
    last_state: Option<ipc::State>,
    /// Windows whose DWM border we colored, and with which color.
    borders: HashMap<isize, u32>,
    /// DWM attributes (corners, title bar, backdrop) we set on windows.
    decor_on: HashMap<isize, dwm::Attrs>,
    /// The window whose title bar has the focused colors (`caption_color_inactive`).
    caption_focus: Option<isize>,
    /// Scratchpad: windows outside workspaces, hidden until summoned.
    scratch: Vec<isize>,
    scratch_shown: bool,
    /// Alpha each window is currently dimmed to (the original is in the journal).
    alpha_now: HashMap<isize, u8>,
    /// Windows whose transparency the animator is driving right now (appearing, workspace switch).
    ramping: BTreeSet<isize>,
    /// New tiled windows that still need the appear animation.
    opening: HashSet<isize>,
    /// Window groups (tabs). Only the active tab of a group is in the tree; the others are cloaked.
    groups: Groups,
    /// Where the tab strip of each group is (group id), for the workspaces on screen.
    strips: HashMap<u32, Rect>,
    /// Tabs that have just been shown: they go straight to their place, without the move animation.
    snap: HashSet<isize>,
    /// Windows Explorer would not hide yet, and how many times we have asked.
    unhidden: HashMap<isize, u32>,
    /// A `Msg::RetryHide` is on its way.
    hide_retry: bool,
    /// Counts entries into submaps, so that a late `Msg::SubmapIdle` is told apart.
    submap_gen: u64,
    /// The banner about the active submap: its text and monitor.
    mode_note: Option<(String, Rect)>,
    pub running: bool,
}

impl Wm {
    pub fn new(cfg: Config, journal: Journal) -> Wm {
        let mut wm = Wm {
            cfg,
            wins: HashMap::new(),
            ws: (0..WORKSPACES).map(|_| Workspace::default()).collect(),
            mons: vec![],
            focused_mon: 0,
            prev_ws: None,
            dirty: BTreeSet::new(),
            cloaker: Cloaker::new(),
            journal,
            our_pid: std::process::id(),
            elevated: win::self_elevated(),
            targets: HashMap::new(),
            mins: layout::Mins::new(),
            verify_rounds: 0,
            layout_gen: 0,
            pending: HashMap::new(),
            mon_memory: HashMap::new(),
            home: vec![None; WORKSPACES],
            suppress_follow_until: Instant::now(),
            last_rehook: Instant::now(),
            launch_from: None,
            launched: Vec::new(),
            explorer_tray: taskbar::explorer_tray().map(win::val).unwrap_or(0),
            shell_pid: 0,
            last_state: None,
            borders: HashMap::new(),
            decor_on: HashMap::new(),
            caption_focus: None,
            scratch: vec![],
            scratch_shown: false,
            alpha_now: HashMap::new(),
            ramping: BTreeSet::new(),
            opening: HashSet::new(),
            groups: Groups::default(),
            strips: HashMap::new(),
            snap: HashSet::new(),
            unhidden: HashMap::new(),
            hide_retry: false,
            submap_gen: 0,
            mode_note: None,
            running: true,
        };
        wm.apply_anim_cfg();
        wm.mons = monitors::enumerate()
            .into_iter()
            .enumerate()
            .map(|(i, info)| Monitor { info, ws: i.min(WORKSPACES - 1) })
            .collect();
        let start = initial_workspaces(&wm.mons, &wm.cfg.pinned);
        for (i, ws) in start.into_iter().enumerate() {
            wm.set_mon_ws(i, ws);
        }
        for m in &wm.mons {
            log::info(format!(
                "monitor {} \"{}\" {:?} dpi {} → workspace {}",
                m.info.device,
                m.info.name,
                m.info.rect,
                m.info.dpi,
                m.ws + 1
            ));
        }
        wm
    }

    // ---------- queries ----------

    fn ws_monitor(&self, ws: usize) -> Option<usize> {
        self.mons.iter().position(|m| m.ws == ws)
    }

    /// Monitor `mon` shows workspace `ws`; from now on `ws` "lives" on this monitor.
    fn set_mon_ws(&mut self, mon: usize, ws: usize) {
        let changed = self.mons[mon].ws != ws;
        self.mons[mon].ws = ws;
        if changed {
            hooks::emit(&self.cfg.hooks, HookEvent::Workspace { ws: ws + 1, monitor: mon + 1 });
        }
        self.home[ws] = Some(self.mons[mon].info.id.clone());
    }

    /// The monitor a workspace is pinned to in the config (`[workspaces]`).
    fn pinned_mon(&self, ws: usize) -> Option<usize> {
        self.cfg.pinned[ws].as_deref().and_then(|spec| resolve_monitor(&self.mons, spec))
    }

    /// Where a hidden workspace should appear: the pinned monitor, otherwise its own monitor
    /// if it has windows. An empty workspace lives nowhere (as in i3): `None`.
    fn home_mon(&self, ws: usize) -> Option<usize> {
        self.pinned_mon(ws).or_else(|| {
            if self.ws_windows(ws).is_empty() {
                return None;
            }
            let id = self.home[ws].as_deref()?;
            self.mons.iter().position(|m| m.info.id == id)
        })
    }

    fn is_visible_ws(&self, ws: usize) -> bool {
        self.ws_monitor(ws).is_some()
    }

    fn current_ws(&self) -> usize {
        self.mons.get(self.focused_mon).map(|m| m.ws).unwrap_or(0)
    }

    fn monitor_at(&self, x: i32, y: i32) -> Option<usize> {
        self.mons.iter().position(|m| m.info.rect.contains(x, y))
    }

    fn monitor_of_rect(&self, r: &Rect) -> usize {
        let (cx, cy) = r.center();
        self.monitor_at(cx, cy)
            .or_else(|| (0..self.mons.len()).max_by_key(|&i| self.mons[i].info.rect.area_overlap(r)))
            .unwrap_or(0)
    }

    /// Gaps (inner, outer) in physical px for workspace `ws` on monitor `mon`:
    /// per-workspace / per-monitor overrides and smart_gaps (a single tiled window gets no gaps).
    fn gaps(&self, mon: usize, ws: usize) -> (i32, i32) {
        let g = &self.cfg.gaps;
        if g.smart_gaps && self.ws[ws].tree.len() <= 1 {
            return (0, 0);
        }
        let (inner, outer) = if g.workspace.is_empty() && g.monitor.is_empty() {
            (g.inner, g.outer)
        } else {
            g.resolve(ws, |spec| resolve_monitor(&self.mons, spec) == Some(mon))
        };
        let m = &self.mons[mon].info;
        (m.scale(inner), m.scale(outer))
    }

    /// Workspace layout: chosen by command or from the config.
    fn ws_layout(&self, ws: usize) -> LayoutKind {
        self.ws[ws].layout.unwrap_or_else(|| self.cfg.layout.kind_for(ws))
    }

    /// (fraction, count) of master windows in the master layout.
    fn master_params(&self, ws: usize) -> (f32, usize) {
        let s = &self.ws[ws];
        (
            s.master_ratio.unwrap_or(self.cfg.layout.master_ratio).clamp(0.1, 0.9),
            s.master_count.unwrap_or(self.cfg.layout.master_count).clamp(1, 9),
        )
    }

    /// Window rule (if any).
    fn rule_of(&self, h: isize) -> Option<&Rule> {
        self.wins.get(&h).and_then(|w| w.rule.as_ref())
    }

    /// Monitor work area for tiles (with gaps and space reserved for the bar/dock).
    fn tile_area(&self, mon: usize) -> Rect {
        self.tile_area_ws(mon, self.mons[mon].ws)
    }

    /// Same for workspace `ws` on monitor `mon` (its own gaps, even if it is hidden).
    fn tile_area_ws(&self, mon: usize, ws: usize) -> Rect {
        let m = &self.mons[mon].info;
        let (_, o) = self.gaps(mon, ws);
        let top = m.scale(self.cfg.reserve.top);
        let bottom = m.scale(self.cfg.reserve.bottom);
        m.work.shrink(o, o + top, o, o + bottom)
    }

    fn ws_windows(&self, ws: usize) -> Vec<isize> {
        let w = &self.ws[ws];
        let mut v = w.tree.leaves();
        v.extend(w.floating.iter().copied());
        // minimized tiled windows and background tabs are not in the tree, but still belong to the workspace
        let extra: Vec<isize> =
            self.wins.iter().filter(|(h, x)| x.ws == ws && !v.contains(h)).map(|(h, _)| *h).collect();
        v.extend(extra);
        v
    }

    /// The windows of `ws` that are on screen when it is: all but the background tabs.
    fn ws_shown(&self, ws: usize) -> Vec<isize> {
        self.ws_windows(ws).into_iter().filter(|h| !self.groups.is_hidden(*h)).collect()
    }

    /// Active managed window: the foreground one if it is ours and visible, otherwise the workspace focus.
    fn focused_window(&self) -> Option<isize> {
        let fg = win::foreground();
        if let Some(w) = self.wins.get(&fg)
            && self.is_visible_ws(w.ws)
            && !self.groups.is_hidden(fg)
        {
            return Some(fg);
        }
        self.ws[self.current_ws()].focus.filter(|h| self.wins.contains_key(h))
    }

    // ---------- hiding ----------

    fn cloak(&mut self, hs: &[isize]) {
        if hs.is_empty() {
            return;
        }
        self.journal.add_cloaked(hs);
        let mut failed = vec![];
        for &h in hs {
            let Err(e) = self.cloaker.set(h, true) else {
                self.unhidden.remove(&h);
                continue;
            };
            // Explorer learns about a new window a few hundred ms after it appears, and starts from
            // scratch after a restart: until then it cannot hide it. The window stays in the journal.
            let tries = self.unhidden.entry(h).or_default();
            *tries += 1;
            if *tries >= HIDE_TRIES || !win::exists(h) {
                self.unhidden.remove(&h);
                if win::exists(h) {
                    log::warn(format!("failed to hide {h:#x}: {e}"));
                }
                failed.push(h);
            }
        }
        self.journal.remove_cloaked(&failed);
        if !self.unhidden.is_empty() && !std::mem::replace(&mut self.hide_retry, true) {
            msg::send_later(HIDE_RETRY, Msg::RetryHide);
        }
    }

    /// Hide what could not be hidden before. A window that was shown or closed since is not in the list.
    fn retry_hide(&mut self) {
        self.hide_retry = false;
        let hs: Vec<isize> = self.unhidden.keys().copied().collect();
        self.cloak(&hs);
    }

    /// Windows shows a hidden window again by itself when a late activation reaches it (tabs or workspaces
    /// switched quickly). The journal knows what must be hidden: hide it again, a moment later, because
    /// after Alt+Tab onto it the activation comes next, and then it is meant to be seen.
    fn rehide(&mut self, hs: &[isize]) {
        for &h in hs {
            if self.wins.contains_key(&h)
                && self.journal.data.cloaked.contains(&h)
                && !self.unhidden.contains_key(&h)
                && win::cloaked(h) == 0
            {
                log::info(format!("hidden window {h:#x} is visible again, hiding it"));
                self.unhidden.insert(h, 0);
            }
        }
        if !self.unhidden.is_empty() && !std::mem::replace(&mut self.hide_retry, true) {
            msg::send_later(HIDE_RETRY, Msg::RetryHide);
        }
    }

    fn uncloak(&mut self, hs: &[isize]) {
        if hs.is_empty() {
            return;
        }
        for &h in hs {
            self.unhidden.remove(&h);
            // a window Explorer does not know yet cannot be hidden either
            if let Err(e) = self.cloaker.set(h, false)
                && win::cloaked(h) != 0
            {
                log::warn(format!("failed to show {h:#x}: {e}"));
            }
        }
        self.journal.remove_cloaked(hs);
    }

    // ---------- window management ----------

    /// Initial scan: put already open windows on the workspaces of their monitors.
    pub fn scan(&mut self) {
        let mut list = win::top_level_windows();
        list.reverse(); // bottom to top: the topmost window is added last and gets focus
        for h in list {
            if self.wins.contains_key(&h) {
                continue;
            }
            let ws = win::frame_rect(h).map(|r| self.mons.get(self.monitor_of_rect(&r)).map(|m| m.ws).unwrap_or(0));
            self.manage(h, ws, false);
        }
        let fg = win::foreground();
        if let Some(w) = self.wins.get(&fg)
            && let Some(m) = self.ws_monitor(w.ws)
        {
            self.focused_mon = m;
        }
        log::info(format!("managing {} windows", self.wins.len()));
    }

    /// Try to take a window under management. `ws_hint` says where to put it (the current one by default).
    fn manage(&mut self, h: isize, ws_hint: Option<usize>, retry: bool) {
        if self.wins.contains_key(&h) || self.scratch.contains(&h) {
            return;
        }
        let info = win::info(h);
        let verdict = win::classify(&info, self.our_pid);
        let rule = self.cfg.rule_for(&info.exe, &info.class, &info.title).cloned();
        let mut floating = match verdict {
            win::Verdict::Ignore => return,
            win::Verdict::NotYet => {
                if retry {
                    let n = self.pending.entry(h).or_insert(0);
                    if *n < 4 {
                        *n += 1;
                        let delay = 150u64 << *n; // 300, 600, 1200, 2400 ms
                        msg::send_later(Duration::from_millis(delay), Msg::Shown(h));
                    } else {
                        self.pending.remove(&h);
                    }
                }
                return;
            }
            win::Verdict::Float => true,
            win::Verdict::Tile => false,
        };
        self.pending.remove(&h);
        let (mut ws, mut why) = match ws_hint {
            Some(w) => (w, "its position"),
            None => self.new_window_ws(h),
        };
        if let Some(r) = &rule {
            match r.action {
                Some(RuleAction::Ignore) => return,
                Some(RuleAction::Float) => floating = true,
                Some(RuleAction::Tile) => floating = false,
                None => {}
            }
            if let Some(n) = r.workspace
                && (1..=WORKSPACES).contains(&n)
            {
                ws = n - 1;
                why = "window rule";
            } else if let Some(m) = r.monitor.as_deref().and_then(|spec| resolve_monitor(&self.mons, spec)) {
                ws = self.mons[m].ws;
                why = "window rule";
            }
        }
        let minimized = win::minimized(h);
        // `retry`: the window has just appeared (not the initial scan / return from the scratchpad):
        // only such windows get the rule geometry, fullscreen and the appear animation
        let new = retry;
        if new {
            log::info(format!(
                "new window [{}] {} → workspace {} on monitor {} ({why})",
                info.exe,
                info.class,
                ws + 1,
                self.ws_monitor(ws).map(|m| (m + 1).to_string()).unwrap_or_else(|| "none (hidden)".into())
            ));
        }
        log::debug(format!(
            "managing {h:#x} [{}] \"{}\" {} → ws {}{}",
            info.exe,
            info.title,
            info.class,
            ws + 1,
            if floating { " (floating)" } else { "" }
        ));
        hooks::emit(&self.cfg.hooks, HookEvent::Open { hwnd: h, exe: info.exe.clone(), title: info.title.clone() });
        self.wins.insert(h, Window { ws, floating, minimized, exe: info.exe, rule: rule.clone() });
        let visible = self.is_visible_ws(ws);
        // a window opened while a group has the focus becomes its tab
        let group = self.ws[ws].focus.filter(|f| {
            new && !floating && !minimized && self.cfg.groups.auto_add && self.groups.of(*f).is_some()
        });
        match group {
            Some(member) => {
                // in front only if it has (or gets) the focus; otherwise its tab waits in the strip
                let front = !visible || win::foreground() == h || self.focus_new(h);
                self.join_group(h, member, front);
            }
            None => self.attach(h, ws, None),
        }
        if new && !minimized && !self.groups.is_hidden(h) && rule.as_ref().is_some_and(|r| r.fullscreen) {
            self.ws[ws].fullscreen = Some(h);
        }
        self.apply_decor(h);
        if !visible {
            self.cloak(&[h]);
        }
        if !new || minimized {
            return;
        }
        let mut geom = if floating { rule.as_ref().and_then(|r| self.rule_rect(h, ws, r)) } else { None };
        let no_anim = rule.as_ref().is_some_and(|r| r.no_anim);
        if visible && !no_anim && self.cfg.decor.animations.open.style != OpenStyle::None {
            if group.is_some() {
                // a new tab takes the place of the old one at once
            } else if !floating {
                // tiled: the animation starts when the layout gives it a place
                self.opening.insert(h);
            } else if let Some(to) = geom.or_else(|| win::frame_rect(h))
                && self.open_anim(h, to)
            {
                geom = None;
            }
        }
        if let Some(g) = geom {
            win::place(h, g);
        }
        if visible && self.focus_new(h) {
            self.focus_window(h, true);
        }
    }

    /// Whether a window that has just opened gets the focus (`[general] focus_new_windows`).
    fn focus_new(&self, h: isize) -> bool {
        let want = match self.cfg.general.focus_new_windows {
            FocusNew::All => true,
            FocusNew::Never => false,
            FocusNew::Launched => self.launch_from.is_some_and(|(_, at)| at.elapsed() < LAUNCH_WINDOW),
        };
        want && win::foreground() != h
    }

    /// Where a newly opened window goes: the monitor it was launched from if that was
    /// recent (focus may have moved while the app was starting), otherwise the focused one.
    fn new_window_ws(&mut self, h: isize) -> (usize, &'static str) {
        self.launched.retain(|(_, _, at)| at.elapsed() < LAUNCH_CHAIN);
        let pid = win::pid(h);
        if let Some((m, at)) = self.launch_from
            && at.elapsed() < LAUNCH_WINDOW
            && let Some(mon) = self.mons.get(m)
        {
            let ws = mon.ws;
            self.note_launched(pid, m);
            return (ws, "launched from this monitor");
        }
        // a later window of an app launched a moment ago (Steam: the updater, then the client, then its helpers)
        if !self.launched.is_empty() && pid != 0 {
            let parent = win::parent_pid(pid);
            let hit = self.launched.iter().rev().find(|(p, _, _)| *p == pid || (parent != 0 && *p == parent)).map(|(_, m, _)| *m);
            if let Some(m) = hit
                && let Some(mon) = self.mons.get(m)
            {
                let ws = mon.ws;
                self.note_launched(pid, m);
                return (ws, "its app was launched from this monitor");
            }
        }
        (self.current_ws(), "focused monitor")
    }

    /// Remember (or refresh) a process placed by a launch, see `launched`.
    fn note_launched(&mut self, pid: u32, mon: usize) {
        if pid == 0 {
            return;
        }
        self.launched.retain(|(p, _, _)| *p != pid);
        self.launched.push((pid, mon, Instant::now()));
        if self.launched.len() > 32 {
            self.launched.remove(0);
        }
    }

    /// Remember the monitor a launch started from (see `new_window_ws`).
    fn note_launch(&mut self, mon: usize) {
        if mon < self.mons.len() {
            self.launch_from = Some((mon, Instant::now()));
        }
    }

    /// Size and position of a floating window from the rule (`size`, `position`) on the workspace's monitor.
    /// Size without position: centered; position without size: size as is.
    fn rule_rect(&self, h: isize, ws: usize, r: &Rule) -> Option<Rect> {
        if r.size.is_none() && r.position.is_none() {
            return None;
        }
        let mon = self.ws_monitor(ws).unwrap_or(self.focused_mon);
        let m = &self.mons.get(mon)?.info;
        let area = self.tile_area_ws(mon, ws);
        let cur = win::frame_rect(h)?;
        let scale = |v: i32| m.scale(v);
        let (w, hh) = match r.size.as_deref().and_then(crate::config::parse_size) {
            Some((dw, dh)) => (dw.resolve(area.w, scale).max(50), dh.resolve(area.h, scale).max(50)),
            None => (cur.w, cur.h),
        };
        let center = (area.x + (area.w - w) / 2, area.y + (area.h - hh) / 2);
        let (x, y) = match r.position.as_deref() {
            Some(p) if p.trim().eq_ignore_ascii_case("center") => center,
            Some(p) => match crate::config::parse_position(p) {
                Some((dx, dy)) => (area.x + dx.resolve(area.w, scale), area.y + dy.resolve(area.h, scale)),
                None => center,
            },
            None if r.size.is_some() => center,
            None => (cur.x, cur.y),
        };
        Some(Rect::new(x, y, w, hh))
    }

    // ---------- appear animations, transparency ----------

    /// Configure the move animator from the config.
    fn apply_anim_cfg(&self) {
        let s = self.cfg.decor.animations.move_spec(self.cfg.effects.animation_ms);
        anim::set_curve(s.curve);
        anim::set_duration(s.ms);
    }

    /// Transparency a managed window should have (255 = opaque): `[effects]` and the window rule.
    fn alpha_for(&self, h: isize, w: &Window, active: bool) -> u8 {
        if hook::GAME.load(Ordering::Relaxed) || hook::PAUSED.load(Ordering::Relaxed) {
            return 255;
        }
        let r = w.rule.as_ref();
        if r.is_some_and(|r| r.no_opacity)
            || self.cfg.effects.opacity_ignored(&w.exe)
            || self.ws.get(w.ws).is_some_and(|s| s.fullscreen == Some(h))
        {
            return 255;
        }
        let v = if active {
            r.and_then(|r| r.opacity_active).unwrap_or(1.0)
        } else {
            r.and_then(|r| r.opacity_inactive).unwrap_or(self.cfg.effects.inactive_opacity)
        };
        (v.clamp(0.3, 1.0) * 255.0).round() as u8
    }

    /// Prepare a window fade-in: it becomes transparent right away (the original goes to the journal),
    /// then the animator drives alpha to `end`. None means the window cannot be made transparent.
    fn fade_in(&mut self, h: isize, spec: anim::Spec, end: u8) -> Option<anim::Fade> {
        if spec.ms == 0 {
            return None;
        }
        let orig = match self.journal.data.faded.get(&h).copied() {
            Some(o) => {
                win::set_alpha(h, &o, 0);
                o
            }
            None => {
                let o = win::fade(h, 0)?;
                self.journal.add_faded(h, o);
                o
            }
        };
        self.ramping.insert(h);
        self.alpha_now.insert(h, end);
        // when the fade-in ends, a batch, so that update_opacity picks the window up
        msg::send_later(Duration::from_millis(spec.ms as u64 + 50), Msg::GameCheck);
        Some(anim::Fade { orig, from: 0, to: end, spec })
    }

    /// Animation with fade-in; if the animator did not take the window, alpha goes straight to the end value.
    /// true: the animator will bring the window to `to`.
    fn animate_in(
        &mut self,
        h: isize,
        from: Option<Rect>,
        to: Option<Rect>,
        mv: anim::Spec,
        fade: anim::Spec,
        end: u8,
    ) -> bool {
        let f = self.fade_in(h, fade, end);
        let moving = anim::animate(h, from, to, mv, f);
        if let Some(f) = f
            && !anim::fading(h)
        {
            win::set_alpha(h, &f.orig, f.to);
        }
        moving
    }

    /// Appear animation for a window that should end up at `to`. true: the animator will bring it to `to`.
    fn open_anim(&mut self, h: isize, to: Rect) -> bool {
        let a = &self.cfg.decor.animations;
        let (spec, style, k) = (a.open_spec(), a.open.style, a.open.scale.clamp(0.1, 1.0));
        if spec.ms == 0 {
            return false;
        }
        let end = self.wins.get(&h).map(|w| self.alpha_for(h, w, true)).unwrap_or(255);
        if style == OpenStyle::Pop {
            let (w, hh) = (((to.w as f32) * k) as i32, ((to.h as f32) * k) as i32);
            let from = Rect::new(to.x + (to.w - w) / 2, to.y + (to.h - hh) / 2, w.max(1), hh.max(1));
            self.animate_in(h, Some(from), Some(to), spec, spec, end)
        } else {
            self.animate_in(h, None, Some(to), anim::move_spec(), spec, end)
        }
    }

    /// Workspace switch animation `old` -> `new` on monitor `mon`: the `show` windows
    /// (already in place and still hidden) fade in and, for "slide", slide in from the side.
    /// Ends exactly where the windows would be without animation.
    fn ws_anim(&mut self, mon: usize, old: usize, new: usize, show: &[isize]) {
        let a = &self.cfg.decor.animations;
        let (spec, style, dist) = (a.ws_spec(), a.workspace.style, a.workspace.distance.clamp(0.0, 1.0));
        if spec.ms == 0 || hook::GAME.load(Ordering::Relaxed) {
            return;
        }
        let mrect = self.mons[mon].info.rect;
        let sign = if new > old { 1 } else { -1 };
        let (dx, dy) = match style {
            WsStyle::Slide => ((mrect.w as f32 * dist) as i32 * sign, 0),
            WsStyle::Slidevert => (0, (mrect.h as f32 * dist) as i32 * sign),
            _ => (0, 0),
        };
        let focus = self.ws[new].fullscreen.or(self.ws[new].focus);
        for &h in show {
            let Some(w) = self.wins.get(&h) else { continue };
            if w.minimized || w.rule.as_ref().is_some_and(|r| r.no_anim) || win::self_fullscreen(h, &mrect) {
                continue;
            }
            let to = if w.floating { win::frame_rect(h) } else { self.targets.get(&h).copied() };
            let Some(to) = to else { continue };
            let end = self.alpha_for(h, w, Some(h) == focus);
            if (dx, dy) == (0, 0) {
                self.animate_in(h, None, None, spec, spec, end);
            } else if self.journal.data.faded.contains_key(&h) || win::layered_alpha(h).is_none() {
                // slide only together with fade-in (otherwise the jump to the start is visible): windows that
                // are already layered on their own (may paint themselves via UpdateLayeredWindow) get no animation
                self.animate_in(h, Some(Rect::new(to.x + dx, to.y + dy, to.w, to.h)), Some(to), spec, spec, end);
            }
        }
        if spec.ms > 300 {
            // layout verification skips windows still in flight; check again after the animation
            msg::send_later(Duration::from_millis(spec.ms as u64 + 60), Msg::VerifyLayout(self.layout_gen));
        }
    }

    /// Window DWM attributes (corners, title bar, backdrop) from `[decor]` and the rule. Sets only what
    /// changed; restores whatever is no longer needed. Originals go to the journal before the change.
    fn apply_decor(&mut self, h: isize) {
        let t = crate::theme::current();
        let rule = self.rule_of(h).and_then(|r| r.decor.as_ref());
        let want = self.cfg.decor.for_window(&t, rule).attrs_for(&t, self.caption_focus == Some(h));
        let prev = self.decor_on.get(&h).copied().unwrap_or_default();
        if want == prev {
            return;
        }
        let have = self.journal.data.decor.get(&h).copied().unwrap_or_default();
        let need = want.without(&have);
        if !need.is_empty() {
            self.journal.add_decor(h, dwm::original(h, &need));
        }
        let orig = self.journal.data.decor.get(&h).copied().unwrap_or_default();
        dwm::restore(h, &orig.masked(&prev.without(&want)));
        dwm::apply(h, &want.changed_from(&prev));
        if want.is_empty() {
            self.decor_on.remove(&h);
        } else {
            self.decor_on.insert(h, want);
        }
    }

    /// The window is no longer managed: restore its DWM decoration.
    fn forget_decor(&mut self, h: isize) {
        self.decor_on.remove(&h);
        self.borders.remove(&h);
        self.opening.remove(&h);
        if let Some(orig) = self.journal.data.decor.get(&h).copied() {
            if win::exists(h) {
                dwm::restore(h, &orig);
            }
            self.journal.remove_decor(&[h]);
        }
    }

    /// Adds a window to the workspace structures (tree or floating).
    fn attach(&mut self, h: isize, ws: usize, target: Option<isize>) {
        // first window on a hidden empty workspace: it is born on the monitor you are on now
        let empty = !self.wins.iter().any(|(k, w)| *k != h && w.ws == ws);
        if empty && !self.is_visible_ws(ws) && self.pinned_mon(ws).is_none() {
            self.home[ws] = self.mons.get(self.focused_mon).map(|m| m.info.id.clone());
        }
        let Some(w) = self.wins.get_mut(&h) else { return };
        w.ws = ws;
        let (floating, minimized) = (w.floating, w.minimized);
        if floating {
            if !self.ws[ws].floating.contains(&h) {
                self.ws[ws].floating.push(h);
            }
        } else if !minimized {
            let area = self.ws_monitor(ws).map(|m| self.tile_area(m)).unwrap_or(Rect::new(0, 0, 1920, 1080));
            let target = target.or(self.ws[ws].focus).filter(|t| self.ws[ws].tree.contains(*t));
            self.ws[ws].tree.insert(h, target, area, self.cfg.layout.split_ratio);
        }
        if !minimized {
            self.ws[ws].focus = Some(h);
        }
        self.dirty.insert(ws);
    }

    /// Removes a window from the workspace structures (the window itself stays in `wins`) and from its
    /// group: the neighbouring tab takes its place.
    fn detach(&mut self, h: isize) {
        let next = self.groups.leave(h, self.cfg.groups.keep_last);
        self.unlink(h, next);
    }

    /// The part of `detach` without groups. `next`: the tab that takes the tile over.
    fn unlink(&mut self, h: isize, next: Option<isize>) {
        let Some(w) = self.wins.get(&h) else { return };
        let ws = w.ws;
        let s = &mut self.ws[ws];
        match next {
            Some(n) => {
                s.tree.replace(h, n);
            }
            None => {
                s.tree.remove(h);
            }
        }
        s.floating.retain(|x| *x != h);
        if s.fullscreen == Some(h) {
            s.fullscreen = None;
        }
        if s.focus == Some(h) {
            s.focus = next.or_else(|| s.tree.leaves().last().copied()).or_else(|| s.floating.last().copied());
        }
        let place = self.targets.remove(&h);
        if let Some(n) = next {
            if let Some(r) = place {
                self.targets.insert(n, r);
            }
            if self.is_visible_ws(ws) {
                self.reveal(n);
            }
        }
        self.dirty.insert(ws);
    }

    // ---------- groups (tabs) ----------

    /// Puts a background tab where its group is and shows it.
    fn reveal(&mut self, h: isize) {
        anim::cancel(h);
        if let Some(r) = self.targets.get(&h).copied() {
            win::place(h, r);
        }
        self.snap.insert(h);
        self.uncloak(&[h]);
    }

    /// Makes a background tab the visible one; does nothing for any other window.
    fn show_tab(&mut self, h: isize) {
        let Some(old) = self.groups.activate(h) else { return };
        let Some(ws) = self.wins.get(&h).map(|w| w.ws) else { return };
        let s = &mut self.ws[ws];
        s.tree.replace(old, h);
        // the tile, the focus and fullscreen belong to the group: they pass on
        if s.focus == Some(old) {
            s.focus = Some(h);
        }
        if s.fullscreen == Some(old) {
            s.fullscreen = Some(h);
        }
        if let Some(r) = self.targets.remove(&old) {
            self.targets.insert(h, r);
        }
        if self.is_visible_ws(ws) {
            // first the new one (under the old), then hide the old one: no flash of the desktop
            self.reveal(h);
            self.cloak(&[old]);
        }
        self.dirty.insert(ws);
    }

    /// A managed window that has no tile becomes a tab of `member`'s group: the visible one if `front`.
    fn join_group(&mut self, h: isize, member: isize, front: bool) {
        let Some(ws) = self.wins.get(&member).map(|w| w.ws) else { return };
        if let Some(w) = self.wins.get_mut(&h) {
            w.ws = ws;
        }
        if !self.groups.join(member, h) {
            return;
        }
        if front {
            self.show_tab(h);
        } else {
            self.cloak(&[h]);
        }
        self.dirty.insert(ws);
    }

    /// Height of the tab strip and the gap under it on monitor `mon`, physical px.
    fn strip_size(&self, mon: usize) -> (i32, i32) {
        let g = &self.cfg.groups;
        // the shell draws the strip: without it there is nothing to leave room for
        if g.height <= 0 || !self.cfg.general.shell {
            return (0, 0);
        }
        let m = &self.mons[mon].info;
        (m.scale(g.height), m.scale(g.gap.max(0)))
    }

    /// The visible tab of the group whose strip is at this point.
    fn strip_at(&self, x: i32, y: i32) -> Option<isize> {
        self.group_states().into_iter().find(|g| g.strip.is_some_and(|r| r.contains(x, y))).map(|g| g.active)
    }

    /// Groups for the shell and scripts.
    fn group_states(&self) -> Vec<ipc::GroupState> {
        self.groups
            .iter()
            .filter_map(|g| {
                let active = g.active()?;
                let ws = self.wins.get(&active)?.ws;
                let strip = self.strips.get(&g.id).copied().filter(|_| self.is_visible_ws(ws));
                Some(ipc::GroupState { id: g.id, ws: ws + 1, tabs: g.tabs.clone(), active, strip })
            })
            .collect()
    }

    fn unmanage(&mut self, h: isize) {
        if !self.wins.contains_key(&h) {
            return;
        }
        let ws = self.wins[&h].ws;
        let was_foreground = win::foreground() == h || !win::exists(h);
        self.detach(h);
        self.groups.forget(h);
        self.wins.remove(&h);
        self.mins.remove(&h);
        self.unhidden.remove(&h);
        self.forget_decor(h);
        hooks::emit(&self.cfg.hooks, HookEvent::Close { hwnd: h });
        if self.journal.data.cloaked.contains(&h) {
            self.journal.remove_cloaked(&[h]);
        }
        log::debug(format!("no longer managing {h:#x}"));
        // Windows activates the "next" window by itself, often from a hidden workspace. Pass focus ourselves.
        if was_foreground && self.ws_monitor(ws) == Some(self.focused_mon) {
            self.suppress_follow();
            self.focus_ws(ws, false);
        }
    }

    fn suppress_follow(&mut self) {
        self.suppress_follow_until = Instant::now() + Duration::from_millis(500);
    }

    // ---------- focus ----------

    fn focus_window(&mut self, h: isize, warp: bool) {
        self.show_tab(h);
        let Some(w) = self.wins.get(&h) else { return };
        let ws = w.ws;
        let new_mon = self.ws_monitor(ws).unwrap_or(self.focused_mon);
        let mon_changed = new_mon != self.focused_mon;
        self.focused_mon = new_mon;
        self.ws[ws].focus = Some(h);
        if !win::focus(h) {
            log::debug(format!("SetForegroundWindow({h:#x}) refused"));
        }
        if warp && mon_changed && self.cfg.general.mouse_follows_focus {
            let r = self.targets.get(&h).copied().or_else(|| win::frame_rect(h));
            if let Some(r) = r {
                let (x, y) = r.center();
                win::set_cursor(x, y);
            }
        }
    }

    /// Focuses the "main" window of the workspace, or the desktop if the workspace is empty.
    fn focus_ws(&mut self, ws: usize, warp: bool) {
        let s = &self.ws[ws];
        let pick = s
            .fullscreen
            .or(s.focus)
            .filter(|h| self.wins.get(h).map(|w| !w.minimized && w.ws == ws).unwrap_or(false))
            .or_else(|| s.tree.leaves().last().copied())
            .or_else(|| s.floating.iter().rev().copied().find(|h| !self.wins[h].minimized));
        match pick {
            Some(h) => self.focus_window(h, warp),
            None => {
                win::focus_desktop();
                if let Some(m) = self.ws_monitor(ws) {
                    let changed = m != self.focused_mon;
                    self.focused_mon = m;
                    if warp && changed && self.cfg.general.mouse_follows_focus {
                        let (x, y) = self.mons[m].info.rect.center();
                        win::set_cursor(x, y);
                    }
                }
            }
        }
    }

    // ---------- layout ----------

    fn apply_layout(&mut self, ws: usize, verify: bool) {
        let Some(mon) = self.ws_monitor(ws) else { return };
        let mrect = self.mons[mon].info.rect;
        let area = self.tile_area_ws(mon, ws);
        let (inner, _) = self.gaps(mon, ws);
        let (strip, strip_gap) = self.strip_size(mon);
        let rects = match self.ws_layout(ws) {
            LayoutKind::Dwindle => {
                self.ws[ws].tree.reorient(area, inner);
                if self.groups.iter().next().is_none() {
                    self.ws[ws].tree.layout_with(area, inner, &self.mins)
                } else {
                    let mins = groups::cell_mins(&self.mins, &self.groups, strip + strip_gap);
                    self.ws[ws].tree.layout_with(area, inner, &mins)
                }
            }
            LayoutKind::Master => {
                let (ratio, count) = self.master_params(ws);
                let wins = self.ws[ws].tree.leaves();
                layout::master_layout(&wins, area, inner, ratio, count, self.cfg.layout.master_side)
            }
        };
        let fs = self.ws[ws].fullscreen;
        for (h, r) in &rects {
            let mut r = *r;
            let own_fs = win::self_fullscreen(*h, &mrect);
            if let Some(id) = self.groups.of(*h).map(|g| g.id) {
                let (tabs, rest) = groups::split_cell(r, strip, strip_gap);
                r = rest;
                // no tabs under a fullscreen window (one that covers the monitor by itself, the shell notices)
                match tabs.filter(|_| fs.is_none()) {
                    Some(t) => self.strips.insert(id, t),
                    None => self.strips.remove(&id),
                };
            }
            if Some(*h) == fs || own_fs {
                continue;
            }
            self.place_tile(*h, r, verify);
            self.targets.insert(*h, r);
        }
        if let Some(h) = fs {
            if verify && let Some(fr) = win::frame_rect(h) && !fr.near(&mrect, 2) {
                log::info(format!(
                    "window {h:#x} [{}] did not go fullscreen ({}x{} @ {},{}), placing it in two steps",
                    self.wins.get(&h).map(|w| w.exe.as_str()).unwrap_or("?"),
                    fr.w,
                    fr.h,
                    fr.x,
                    fr.y
                ));
            }
            self.place_tile(h, mrect, verify);
            win::raise(h);
            self.targets.insert(h, mrect);
        }
        // Floating windows left on another monitor after a move go to the center of this one.
        for h in self.ws[ws].floating.clone() {
            if self.wins.get(&h).map(|w| w.minimized).unwrap_or(true) {
                continue;
            }
            if let Some(r) = win::frame_rect(h)
                && self.monitor_of_rect(&r) != mon
            {
                let w = r.w.min(area.w);
                let hh = r.h.min(area.h);
                let (cx, cy) = area.center();
                anim::cancel(h);
                win::place(h, Rect::new(cx - w / 2, cy - hh / 2, w, hh));
            }
        }
        if !verify {
            self.layout_gen += 1;
            self.verify_rounds = 0;
            msg::send_later(Duration::from_millis(400), Msg::VerifyLayout(self.layout_gen));
        }
    }

    /// Place a tiled window at `r`: with animation (move or appear) if possible.
    fn place_tile(&mut self, h: isize, r: Rect, verify: bool) {
        // during verification a window that did not land in place is placed in two steps (see win::place_split)
        if verify {
            // the animation should have finished by now; if not, verification does not interrupt it
            if !anim::active(h) {
                win::place_split(h, r);
            }
            return;
        }
        if self.opening.remove(&h) && self.open_anim(h, r) {
            return;
        }
        if self.snap.contains(&h) {
            win::place(h, r);
            return;
        }
        if self.rule_of(h).is_some_and(|r| r.no_anim) || !anim::start(h, r) {
            win::place(h, r);
        }
    }

    /// Windows with a minimum size (Claude, Telegram…) do not shrink to their cell
    /// and overlap their neighbours. We move the tree border so they get enough room.
    /// The minimum is the one the window itself gives Windows (WM_GETMINMAXINFO), asked when it
    /// did not fit its cell or already has one: guessing it from the window's size took windows
    /// that resize a beat late (Electron, mid-animation) for huge ones. A window that does not
    /// answer has none and overlaps its neighbour, as tiled windows do in i3 / Hyprland.
    /// Returns (a minimum changed, check again later: a window is still moving).
    fn learn_min_sizes(&mut self, ws: usize) -> (bool, bool) {
        let (mut changed, mut again) = (false, false);
        if self.ws[ws].fullscreen.is_some() {
            return (false, false);
        }
        for h in self.ws[ws].tree.leaves() {
            let (Some(target), Some(actual)) = (self.targets.get(&h).copied(), win::frame_rect(h)) else { continue };
            if win::minimized(h) {
                continue;
            }
            // mid-animation (opening, moving) a window is any size: check it once it has landed
            if anim::active(h) {
                again = true;
                continue;
            }
            let old = self.mins.get(&h).copied();
            let overflows = actual.w > target.w + 4 || actual.h > target.h + 4;
            if !overflows && old.is_none() {
                continue;
            }
            let new = win::min_frame(h, MIN_ASK_MS);
            if new != old {
                let exe = self.wins.get(&h).map(|w| w.exe.as_str()).unwrap_or("?");
                match new {
                    Some((w, hh)) => {
                        log::info(format!("window {h:#x} [{exe}] has a minimum size of {w}x{hh}, accounting for it in the layout"));
                        self.mins.insert(h, (w, hh));
                    }
                    None => {
                        self.mins.remove(&h);
                    }
                }
                changed = true;
            }
        }
        (changed, again)
    }

    fn flush(&mut self) {
        let dirty = std::mem::take(&mut self.dirty);
        for ws in dirty {
            if self.is_visible_ws(ws) {
                self.apply_layout(ws, false);
            }
        }
        self.snap.clear();
        let groups = &self.groups;
        self.strips.retain(|id, _| groups.exists(*id));
    }

    // ---------- workspaces ----------

    /// Alt+N as in i3/Hyprland: a workspace lives on its own monitor.
    /// - already visible on another monitor -> focus and cursor go there;
    /// - hidden -> appears on its own monitor (pinned or where it was), focus goes there;
    /// - empty -> opens on the monitor you are on now.
    ///
    /// With `workspace_on_current_monitor = true`, N is pulled to the current monitor (swap).
    fn switch_ws(&mut self, mut target: usize) {
        let mon = self.focused_mon;
        let cur = self.current_ws();
        if target == cur {
            match self.prev_ws {
                Some(p) if self.cfg.general.workspace_back_and_forth && p != cur => target = p,
                _ => {
                    self.osd(mon);
                    return;
                }
            }
        }
        self.prev_ws = Some(cur);
        let pull = self.cfg.general.workspace_on_current_monitor;
        if let Some(other) = self.ws_monitor(target) {
            if pull {
                log::info(format!("workspace {}: swapping monitors {} and {}", target + 1, mon + 1, other + 1));
                self.set_mon_ws(other, cur);
                self.set_mon_ws(mon, target);
                self.suppress_follow();
                self.apply_layout(cur, false);
                self.apply_layout(target, false);
                self.focus_ws(target, false);
                self.osd(mon);
            } else {
                log::info(format!("workspace {} is on monitor {}, focusing it", target + 1, other + 1));
                self.focus_ws(target, true);
                self.osd(other);
            }
            return;
        }
        let dest = if pull { mon } else { self.home_mon(target).unwrap_or(mon) };
        let old = self.mons[dest].ws;
        log::info(format!("workspace {} → {} on monitor {}", old + 1, target + 1, dest + 1));
        self.set_mon_ws(dest, target);
        self.suppress_follow();
        self.osd(dest);
        // first put the new windows in place (they are still hidden), show them, then hide the old ones
        self.apply_layout(target, false);
        let show = self.ws_shown(target);
        let hide = self.ws_windows(old);
        self.ws_anim(dest, old, target, &show);
        self.uncloak(&show);
        self.cloak(&hide);
        self.focus_ws(target, true);
    }

    /// Move the current workspace to the neighbouring monitor; that monitor gives its workspace here.
    fn cmd_move_ws_to_monitor(&mut self, dir: Dir) {
        let mon = self.focused_mon;
        let Some(m) = self.mons.get(mon) else { return };
        let Some(dest) = self.monitor_in_dir(m.info.rect, dir) else { return };
        let (a, b) = (self.mons[mon].ws, self.mons[dest].ws);
        log::info(format!("workspace {} → monitor {} ({} → monitor {})", a + 1, dest + 1, b + 1, mon + 1));
        self.set_mon_ws(dest, a);
        self.set_mon_ws(mon, b);
        self.suppress_follow();
        self.apply_layout(a, false);
        self.apply_layout(b, false);
        self.focus_ws(a, true);
        self.osd(dest);
    }

    /// A short hint with the workspace number in the center of the monitor (while there is no bar).
    fn osd(&self, mon: usize) {
        if let Some(m) = self.mons.get(mon) {
            let busy: Vec<bool> = (0..WORKSPACES).map(|w| !self.ws_windows(w).is_empty()).collect();
            crate::osd::show(m.ws, busy, m.info.rect, m.info.dpi);
        }
    }

    fn move_to_ws(&mut self, h: isize, target: usize, insert_next_to: Option<isize>) {
        let Some(w) = self.wins.get(&h) else { return };
        let from = w.ws;
        if from == target {
            return;
        }
        let was_visible = self.is_visible_ws(from);
        // a group moves as a whole: `h` is its tile, the other members only change the workspace
        let others: Vec<isize> = match self.groups.of(h) {
            Some(g) => g.members().into_iter().filter(|m| *m != h).collect(),
            None => vec![],
        };
        self.show_tab(h);
        self.unlink(h, None);
        self.attach(h, target, insert_next_to);
        for m in &others {
            if let Some(w) = self.wins.get_mut(m) {
                w.ws = target;
            }
        }
        // focus on the source workspace is not moved to the new window
        if self.is_visible_ws(target) {
            self.uncloak(&[h]);
        } else {
            self.ws[target].focus = Some(h);
            self.cloak(&[h]);
            self.cloak(&others);
        }
        if was_visible && self.ws_monitor(from) == Some(self.focused_mon) {
            self.suppress_follow();
            self.focus_ws(from, false);
        }
    }

    // ---------- commands ----------

    /// Rectangles of all visible windows (for finding a neighbour in a direction).
    fn visible_rects(&self, tiled_only: bool) -> Vec<(isize, Rect)> {
        let mut v = vec![];
        for m in &self.mons {
            let s = &self.ws[m.ws];
            for h in s.tree.leaves() {
                if let Some(r) = self.targets.get(&h) {
                    v.push((h, *r));
                }
            }
            if !tiled_only {
                for &h in &s.floating {
                    if !self.wins[&h].minimized
                        && let Some(r) = win::frame_rect(h)
                    {
                        v.push((h, r));
                    }
                }
            }
        }
        v
    }

    fn origin_rect(&self, h: Option<isize>) -> Rect {
        h.and_then(|h| self.targets.get(&h).copied().or_else(|| win::frame_rect(h))).unwrap_or_else(|| {
            let (x, y) = self.mons.get(self.focused_mon).map(|m| m.info.rect.center()).unwrap_or((0, 0));
            Rect::new(x, y, 1, 1)
        })
    }

    fn monitor_in_dir(&self, from: Rect, dir: Dir) -> Option<usize> {
        let rects: Vec<(usize, Rect)> = self.mons.iter().enumerate().map(|(i, m)| (i, m.info.rect)).collect();
        let cur = self.monitor_of_rect(&from);
        layout::neighbor(self.mons[cur].info.rect, dir, &rects).filter(|&i| i != cur)
    }

    fn cmd_focus(&mut self, dir: Dir) {
        let cur = self.focused_window();
        let from = self.origin_rect(cur);
        let cands: Vec<(isize, Rect)> =
            self.visible_rects(false).into_iter().filter(|(h, _)| Some(*h) != cur).collect();
        if let Some(h) = layout::neighbor(from, dir, &cands) {
            self.focus_window(h, true);
        } else if let Some(m) = self.monitor_in_dir(from, dir) {
            let ws = self.mons[m].ws;
            self.focus_ws(ws, true);
        }
    }

    fn cmd_move(&mut self, dir: Dir) {
        let Some(c) = self.focused_window() else { return };
        let ws = self.wins[&c].ws;
        let from = self.origin_rect(Some(c));
        if self.wins[&c].floating {
            if let Some(m) = self.monitor_in_dir(from, dir) {
                let target = self.mons[m].ws;
                self.move_to_ws(c, target, None);
                self.focus_window(c, true);
            }
            return;
        }
        let cands: Vec<(isize, Rect)> = self.visible_rects(true).into_iter().filter(|(h, _)| *h != c).collect();
        match layout::neighbor(from, dir, &cands) {
            Some(n) if self.wins[&n].ws == ws => {
                self.ws[ws].tree.swap(c, n);
                self.dirty.insert(ws);
            }
            Some(n) => {
                let target = self.wins[&n].ws;
                self.move_to_ws(c, target, Some(n));
                self.focus_window(c, true);
            }
            None => {
                if let Some(m) = self.monitor_in_dir(from, dir) {
                    let target = self.mons[m].ws;
                    self.move_to_ws(c, target, None);
                    self.focus_window(c, true);
                }
            }
        }
    }

    fn cmd_resize(&mut self, dir: Dir) {
        let Some(c) = self.focused_window() else { return };
        let ws = self.wins[&c].ws;
        if self.wins[&c].floating {
            if let (Some(r), Some(m)) = (win::frame_rect(c), self.ws_monitor(ws)) {
                let step = (self.mons[m].info.rect.w as f32 * self.cfg.layout.resize_step) as i32;
                let nr = match dir {
                    Dir::Right => Rect::new(r.x, r.y, r.w + step, r.h),
                    Dir::Left => Rect::new(r.x, r.y, (r.w - step).max(200), r.h),
                    Dir::Down => Rect::new(r.x, r.y, r.w, r.h + step),
                    Dir::Up => Rect::new(r.x, r.y, r.w, (r.h - step).max(150)),
                };
                win::place(c, nr);
            }
            return;
        }
        if self.ws_layout(ws) == LayoutKind::Master {
            // master: Right / Down makes the focused window wider (taller), as in dwindle
            let horizontal = matches!(self.cfg.layout.master_side, layout::Side::Left | layout::Side::Right);
            if horizontal != matches!(dir, Dir::Left | Dir::Right) {
                return;
            }
            let (ratio, count) = self.master_params(ws);
            let in_master = self.ws[ws].tree.leaves().iter().position(|x| *x == c).is_some_and(|i| i < count);
            let grow = matches!(dir, Dir::Right | Dir::Down);
            let step = self.cfg.layout.resize_step;
            self.ws[ws].master_ratio = Some((ratio + if grow == in_master { step } else { -step }).clamp(0.1, 0.9));
            self.dirty.insert(ws);
            return;
        }
        if self.ws[ws].tree.resize(c, dir, self.cfg.layout.resize_step) {
            self.dirty.insert(ws);
        }
    }

    /// The workspace layout commands apply to: the focused window's, or the current one.
    fn cmd_ws(&self) -> usize {
        self.focused_window().and_then(|h| self.wins.get(&h)).map(|w| w.ws).unwrap_or_else(|| self.current_ws())
    }

    fn cmd_layout(&mut self, kind: Option<LayoutKind>) {
        let ws = self.cmd_ws();
        let next = kind.unwrap_or(match self.ws_layout(ws) {
            LayoutKind::Dwindle => LayoutKind::Master,
            LayoutKind::Master => LayoutKind::Dwindle,
        });
        log::info(format!("workspace {}: layout {}", ws + 1, next.name()));
        self.ws[ws].layout = Some(next);
        self.dirty.insert(ws);
    }

    fn cmd_master(&mut self, ratio: Option<(f32, bool)>, count: Option<(i32, bool)>) {
        let ws = self.cmd_ws();
        let (r, n) = self.master_params(ws);
        if let Some((v, rel)) = ratio {
            self.ws[ws].master_ratio = Some((if rel { r + v } else { v }).clamp(0.1, 0.9));
        }
        if let Some((v, rel)) = count {
            self.ws[ws].master_count = Some((if rel { n as i32 + v } else { v }).clamp(1, 9) as usize);
        }
        self.dirty.insert(ws);
    }

    fn cmd_toggle_float(&mut self) {
        let Some(c) = self.focused_window() else { return };
        let ws = self.wins[&c].ws;
        self.detach(c);
        let now_floating = {
            let w = self.wins.get_mut(&c).unwrap();
            w.floating = !w.floating;
            w.floating
        };
        self.attach(c, ws, None);
        if now_floating && let Some(m) = self.ws_monitor(ws) {
            let a = self.tile_area(m);
            let (w, h) = (a.w * 6 / 10, a.h * 7 / 10);
            let (cx, cy) = a.center();
            win::place(c, Rect::new(cx - w / 2, cy - h / 2, w, h));
            win::raise(c);
        }
    }

    fn cmd_fullscreen(&mut self) {
        let Some(c) = self.focused_window() else { return };
        let ws = self.wins[&c].ws;
        let s = &mut self.ws[ws];
        s.fullscreen = if s.fullscreen == Some(c) { None } else { Some(c) };
        self.dirty.insert(ws);
    }

    fn cmd_close(&mut self) {
        let fg = win::foreground();
        if fg == 0 {
            return;
        }
        let managed = self.wins.contains_key(&fg);
        if managed || win::classify(&win::info(fg), self.our_pid) != win::Verdict::Ignore {
            win::close(fg);
        }
    }

    /// Alt+[ / ]: previous / next non-empty workspace on this monitor
    /// (like `workspace next_on_output` in i3).
    fn cmd_ws_relative(&mut self, step: isize) {
        let mon = self.focused_mon;
        let cur = self.current_ws() as isize;
        let n = WORKSPACES as isize;
        for i in 1..n {
            let t = ((cur + step * i).rem_euclid(n)) as usize;
            if !self.is_visible_ws(t) && !self.ws_windows(t).is_empty() && self.home_mon(t).unwrap_or(mon) == mon {
                self.switch_ws(t);
                return;
            }
        }
    }

    pub fn reload(&mut self) {
        let (cfg, warnings) = Config::load();
        for w in &warnings {
            log::warn(format!("config: {w}"));
        }
        hook::set_bindings(cfg.bindings.clone());
        hook::set_submaps(cfg.submaps.clone());
        hook::set_once(cfg.once_submaps());
        let hide_before = self.cfg.general.hide_taskbar;
        self.cfg = cfg;
        if let Err(e) = crate::theme::apply(&self.cfg) {
            log::warn(format!("theme: {e}"));
        }
        self.apply_anim_cfg();
        // rules and decoration may have changed: update them for already managed windows
        let hs: Vec<isize> = self.wins.keys().copied().collect();
        for h in hs {
            let exe = self.wins[&h].exe.clone();
            let rule = self.cfg.rule_for(&exe, &win::class(h), &win::title(h)).cloned();
            if let Some(w) = self.wins.get_mut(&h) {
                w.rule = rule;
            }
            self.apply_decor(h);
        }
        if self.cfg.general.hide_taskbar && !hide_before {
            self.hide_taskbar();
        } else if !self.cfg.general.hide_taskbar && hide_before {
            self.restore_taskbar();
        }
        for m in 0..self.mons.len() {
            let ws = self.mons[m].ws;
            self.dirty.insert(ws);
        }
        log::info(format!("config reloaded ({} keys)", self.cfg.bindings.len()));
    }

    fn command(&mut self, c: Command) {
        log::info(format!("command {c:?} (monitor {}, workspace {})", self.focused_mon + 1, self.current_ws() + 1));
        match c {
            Command::Focus(d) => self.cmd_focus(d),
            Command::Move(d) => self.cmd_move(d),
            Command::Resize(d) => self.cmd_resize(d),
            Command::Workspace(n) => self.switch_ws(n - 1),
            Command::WorkspacePrev => self.cmd_ws_relative(-1),
            Command::WorkspaceNext => self.cmd_ws_relative(1),
            Command::MoveToWorkspace(n) => {
                let fg = win::foreground();
                if self.scratch.contains(&fg) {
                    self.unscratch(fg, n - 1);
                } else if let Some(c) = self.focused_window() {
                    self.move_to_ws(c, n - 1, None);
                }
            }
            Command::Scratchpad => self.cmd_scratchpad(),
            Command::MoveToScratchpad => {
                let fg = win::foreground();
                if self.scratch.contains(&fg) {
                    // already there: bring it back to the current workspace
                    let cur = self.current_ws();
                    self.unscratch(fg, cur);
                } else {
                    self.cmd_move_to_scratchpad();
                }
            }
            Command::MoveWorkspaceToMonitor(d) => self.cmd_move_ws_to_monitor(d),
            Command::ToggleSplit => {
                if let Some(c) = self.focused_window() {
                    let ws = self.wins[&c].ws;
                    self.ws[ws].tree.toggle_split(c);
                    self.dirty.insert(ws);
                }
            }
            Command::ToggleFloat => self.cmd_toggle_float(),
            Command::Fullscreen => self.cmd_fullscreen(),
            Command::Close => self.cmd_close(),
            Command::Exec(cmd) => {
                self.note_launch(self.focused_mon);
                launch::spawn(cmd, self.elevated)
            }
            Command::Launcher(tab) => {
                if ipc::clients() == 0 {
                    log::warn("launcher: the shell is not running");
                }
                self.allow_shell_foreground();
                ipc::broadcast(&ipc::Event::Launcher { tab: tab.clone() });
            }
            Command::Cheatsheet => {
                if ipc::clients() == 0 {
                    log::warn("cheatsheet: the shell is not running");
                }
                self.allow_shell_foreground();
                ipc::broadcast(&ipc::Event::Cheatsheet);
            }
            Command::Popup(name) => {
                if ipc::clients() == 0 {
                    log::warn("popup: the shell is not running");
                }
                self.allow_shell_foreground();
                ipc::broadcast(&ipc::Event::Popup { name: name.clone() });
            }
            Command::Reload => self.reload(),
            Command::Pause => {
                let p = !hook::PAUSED.load(Ordering::SeqCst);
                hook::PAUSED.store(p, Ordering::SeqCst);
                hooks::emit(&self.cfg.hooks, HookEvent::Pause(p));
                log::info(if p { "paused: the shortcuts are off until the next pause command" } else { "resumed" });
                self.pause_note(p);
                if !p {
                    self.scan();
                    self.dirty.extend(self.mons.iter().map(|m| m.ws));
                }
            }
            Command::Quit => self.running = false,
            Command::Layout(k) => self.cmd_layout(k),
            Command::MasterRatio { value, relative } => self.cmd_master(Some((value, relative)), None),
            Command::MasterCount { value, relative } => self.cmd_master(None, Some((value, relative))),
            c @ (Command::Submap(_)
            | Command::FocusWindow(_)
            | Command::MoveToMonitor(_)
            | Command::ExecShell(_)
            | Command::Notify(_)
            | Command::Group(_)) => {
                let group = matches!(c, Command::Group(_));
                if let Err(e) = self.script_command(c) {
                    // a key that did nothing says why
                    if let Some(m) = self.mons.get(self.focused_mon).filter(|_| group) {
                        crate::notify::show(&e, m.info.rect, m.info.dpi);
                    }
                    log::warn(e);
                }
            }
        }
    }

    // ---------- events ----------

    fn on_foreground(&mut self, h: isize) {
        self.update_game_mode();
        // Windows activates the next window before we hear that the focused one has closed: handle the close
        // first, or this looks like the user moving to another monitor
        if let Some(gone) = self.ws[self.current_ws()].focus.filter(|f| *f != h && self.wins.contains_key(f) && !win::exists(*f)) {
            self.unmanage(gone);
        }
        if let Some(w) = self.wins.get(&h) {
            hooks::emit(&self.cfg.hooks, HookEvent::Focus { hwnd: h, exe: w.exe.clone(), title: win::title(h) });
        }
        msg::send_later(Duration::from_millis(1500), Msg::GameCheck);
        if self.scratch.contains(&h) && !self.scratch_shown {
            // Alt+Tab onto a hidden scratchpad window: show the scratchpad
            self.cmd_scratchpad();
            return;
        }
        if let Some(w) = self.wins.get(&h) {
            let ws = w.ws;
            if w.minimized {
                return;
            }
            if self.groups.is_hidden(h) {
                // a late event about a tab we have already switched away from
                if win::foreground() != h {
                    return;
                }
                if Instant::now() < self.suppress_follow_until {
                    // Windows activated a background tab by itself (after a close): take the focus back
                    let cur = self.current_ws();
                    self.focus_ws(cur, false);
                    return;
                }
                // Alt+Tab or a notification: the user wants this tab
                self.show_tab(h);
            }
            match self.ws_monitor(ws) {
                Some(m) if m != self.focused_mon && Instant::now() < self.suppress_follow_until => {
                    // Windows activated a window on another monitor by itself (after a close): stay here
                    log::debug(format!("ignoring activation of {h:#x} on monitor {} right after a close", m + 1));
                    let cur = self.current_ws();
                    self.focus_ws(cur, false);
                }
                Some(m) => {
                    self.focused_mon = m;
                    self.ws[ws].focus = Some(h);
                }
                None => {
                    if Instant::now() < self.suppress_follow_until {
                        // Windows activated a hidden window by itself (after a close/switch): take focus back.
                        let cur = self.current_ws();
                        self.focus_ws(cur, false);
                    } else {
                        // The user deliberately activated the window (Alt+Tab, notification): follow it.
                        self.ws[ws].focus = Some(h);
                        self.switch_ws(ws);
                    }
                }
            }
        } else if !win::is_desktop(h)
            && let Some(r) = win::frame_rect(h)
            && win::visible(h)
            && r.w > 1
            && r.h > 1
        {
            // the desktop spans all monitors, so it cannot tell us the monitor
            let m = self.monitor_of_rect(&r);
            // right after a close Windows activates whatever it likes; that is not the user moving
            if m != self.focused_mon && Instant::now() >= self.suppress_follow_until {
                let i = win::info(h);
                log::info(format!(
                    "focused monitor {} → {} (unmanaged window [{}] {})",
                    self.focused_mon + 1,
                    m + 1,
                    i.exe,
                    i.class
                ));
                self.focused_mon = m;
            }
        }
    }

    /// Tells about the pause where the user looks: without it, shortcuts just seem broken.
    fn pause_note(&self, paused: bool) {
        if let Some(m) = self.mons.get(self.focused_mon).filter(|_| self.cfg.general.pause_note) {
            crate::notify::show(&crate::config::pause_text(paused, &self.cfg.bindings), m.info.rect, m.info.dpi);
        }
    }

    fn update_game_mode(&mut self) {
        if !self.cfg.general.game_mode {
            hook::GAME.store(false, Ordering::Relaxed);
            return;
        }
        let fg = win::foreground();
        let state = win::notification_state();
        let covering = fg != 0
            && !self.wins.contains_key(&fg)
            && !win::is_shell_window(fg)
            && win::cloaked(fg) == 0
            && win::frame_rect(fg)
                .map(|r| win::self_fullscreen(fg, &self.mons[self.monitor_of_rect(&r)].info.rect))
                .unwrap_or(false);
        let game = state == 3 || covering;
        if hook::GAME.swap(game, Ordering::Relaxed) != game {
            hooks::emit(&self.cfg.hooks, HookEvent::Game(game));
            if game {
                let i = win::info(fg);
                // the program, not its title (a video or a document name)
                log::info(format!("game mode: hotkeys passed through ([{}] {}, state {state})", i.exe, i.class));
            } else {
                log::info("game mode off");
            }
        }
    }

    fn on_move_size_end(&mut self, h: isize) {
        let Some(w) = self.wins.get(&h).cloned() else { return };
        let (cx, cy) = win::cursor_pos();
        let Some(mon) = self.monitor_at(cx, cy) else {
            self.dirty.insert(w.ws);
            return;
        };
        let target_ws = self.mons[mon].ws;
        if w.floating {
            if target_ws != w.ws {
                self.move_to_ws(h, target_ws, None);
            }
            return;
        }
        // dropped on a tab strip: into that group
        if let Some(member) = self.strip_at(cx, cy)
            && !self.groups.of(member).is_some_and(|g| g.tabs.contains(&h))
        {
            self.detach(h);
            self.join_group(h, member, true);
            self.focus_window(h, false);
            return;
        }
        let under = self.visible_rects(true).into_iter().find(|(o, r)| *o != h && r.contains(cx, cy)).map(|(o, _)| o);
        if target_ws != w.ws {
            self.move_to_ws(h, target_ws, under);
            self.focus_window(h, false);
        } else if let Some(o) = under {
            self.ws[w.ws].tree.swap(h, o);
        }
        self.dirty.insert(w.ws);
    }

    pub fn on_display_changed(&mut self) {
        let fresh = monitors::enumerate();
        let same = fresh.len() == self.mons.len()
            && fresh.iter().zip(&self.mons).all(|(a, b)| {
                a.id == b.info.id && a.device == b.info.device && a.rect == b.info.rect && a.work == b.info.work && a.dpi == b.info.dpi
            });
        if same {
            return;
        }
        hooks::emit(&self.cfg.hooks, HookEvent::Monitors);
        let old = std::mem::take(&mut self.mons);
        for m in &old {
            self.mon_memory.insert(m.info.id.clone(), m.ws);
        }
        let mut used = BTreeSet::new();
        let mut mons = vec![];
        for info in fresh {
            let keep = old.iter().find(|m| m.info.id == info.id).map(|m| m.ws);
            let remembered = self.mon_memory.get(&info.id).copied();
            let pin_dev = |w: usize| {
                self.cfg.pinned[w].as_deref().map(|spec| {
                    let probe = [Monitor { info: info.clone(), ws: 0 }];
                    resolve_monitor(&probe, spec).is_some()
                })
            };
            let ws = keep
                .filter(|w| !used.contains(w))
                .or(remembered.filter(|w| !used.contains(w)))
                .or_else(|| (0..WORKSPACES).find(|w| !used.contains(w) && pin_dev(*w) == Some(true)))
                .or_else(|| {
                    (0..WORKSPACES).find(|w| {
                        !used.contains(w)
                            && pin_dev(*w).is_none()
                            && !old.iter().any(|m| m.ws == *w && m.info.id != info.id)
                    })
                })
                .or_else(|| (0..WORKSPACES).find(|w| !used.contains(w)))
                .unwrap_or(0);
            used.insert(ws);
            log::info(format!("monitor {} \"{}\" {:?} dpi {} → workspace {}", info.device, info.name, info.rect, info.dpi, ws + 1));
            mons.push(Monitor { info, ws });
        }
        self.mons = mons;
        for i in 0..self.mons.len() {
            let ws = self.mons[i].ws;
            self.set_mon_ws(i, ws);
        }
        if self.focused_mon >= self.mons.len() {
            self.focused_mon = 0;
        }
        // hide what is no longer visible, show what became visible
        for m in &old {
            if !self.is_visible_ws(m.ws) {
                let hs = self.ws_windows(m.ws);
                self.cloak(&hs);
            }
        }
        for i in 0..self.mons.len() {
            let ws = self.mons[i].ws;
            if !old.iter().any(|m| m.ws == ws) {
                let hs = self.ws_shown(ws);
                self.uncloak(&hs);
            }
            self.dirty.insert(ws);
        }
    }

    fn on_taskbar_created(&mut self) {
        let now = taskbar::explorer_tray().map(win::val).unwrap_or(0);
        if now == self.explorer_tray {
            // TaskbarCreated was not broadcast by Explorer (e.g. by the shell tray): nothing happened
            return;
        }
        self.explorer_tray = now;
        log::warn("Explorer restarted");
        self.cloaker.reset();
        if self.cfg.general.hide_taskbar {
            taskbar::hide();
        }
        // test 3: cloak survives the restart, but better safe than sorry
        let hidden: Vec<isize> = (0..WORKSPACES)
            .flat_map(|w| self.ws_windows(w).into_iter().map(move |h| (w, h)))
            .filter(|(w, h)| !self.is_visible_ws(*w) || self.groups.is_hidden(*h))
            .map(|(_, h)| h)
            .collect();
        self.cloak(&hidden);
        self.on_display_changed();
    }

    fn on_tick(&mut self) {
        crate::stall::step("tick: dead windows");
        // windows that disappeared without an event
        let dead: Vec<isize> = self.wins.keys().copied().filter(|h| !win::exists(*h)).collect();
        for h in dead {
            self.unmanage(h);
        }
        if self.cfg.general.hide_taskbar {
            crate::stall::step("tick: taskbar");
            taskbar::hide_windows();
        }
        crate::stall::step("tick: game mode");
        self.update_game_mode();
        crate::stall::step("tick: keyboard hook");
        // Windows silently removes an LL hook if its callback ever "hangs". Reinstall it with no gap.
        if hook::looks_dead(last_input_age_ms()) && self.last_rehook.elapsed() > Duration::from_secs(30) {
            self.last_rehook = Instant::now();
            hook::reinstall();
        }
    }

    pub fn handle(&mut self, m: Msg) {
        let paused = hook::PAUSED.load(Ordering::Relaxed);
        match m {
            Msg::Command(c) => self.command(c),
            Msg::PausedKey => {
                // it may have been resumed since
                if paused {
                    log::info("a shortcut was pressed on pause: it went to the program");
                    self.pause_note(true);
                }
            }
            Msg::Shown(h) if !paused => {
                if !self.wins.contains_key(&h) {
                    self.manage(h, None, true);
                    if self.wins.contains_key(&h) && win::foreground() == h {
                        self.on_foreground(h);
                    }
                } else {
                    self.rehide(&[h]);
                }
            }
            Msg::Destroyed(h) | Msg::Hidden(h) => {
                if self.wins.contains_key(&h) && (!win::exists(h) || !win::visible(h)) {
                    self.unmanage(h);
                }
                if self.scratch.contains(&h) && !win::exists(h) {
                    self.scratch.retain(|x| *x != h);
                    self.journal.remove_cloaked(&[h]);
                    self.forget_decor(h);
                    if self.scratch.is_empty() {
                        self.scratch_shown = false;
                    }
                }
            }
            Msg::Foreground(h) if !paused => self.on_foreground(h),
            Msg::MinimizeStart(h) => {
                if let Some(w) = self.wins.get(&h)
                    && !w.minimized
                {
                    // Windows is about to activate the "next" window, possibly from a hidden workspace
                    self.suppress_follow();
                    // the group remembers its minimized tab
                    let next = self.groups.minimize(h);
                    self.unlink(h, next);
                    let w = self.wins.get_mut(&h).unwrap();
                    w.minimized = true;
                    if w.floating {
                        let ws = w.ws;
                        self.ws[ws].floating.push(h);
                    }
                }
            }
            Msg::MinimizeEnd(h) => {
                if let Some(w) = self.wins.get_mut(&h)
                    && w.minimized
                {
                    w.minimized = false;
                    let ws = w.ws;
                    let floating = w.floating;
                    self.ws[ws].floating.retain(|x| *x != h);
                    match self.groups.restore(h) {
                        Return::Tab if !floating => {
                            // back among the tabs; in front if the user restored it, not Windows with the rest
                            if win::foreground() == h || !self.is_visible_ws(ws) {
                                self.show_tab(h);
                            } else {
                                self.cloak(&[h]);
                            }
                            self.dirty.insert(ws);
                        }
                        _ => {
                            self.attach(h, ws, None);
                            // it may have been minimized as a background tab
                            if self.is_visible_ws(ws) && self.journal.data.cloaked.contains(&h) {
                                self.uncloak(&[h]);
                            }
                        }
                    }
                }
            }
            Msg::MoveSizeEnd(h) if !paused => self.on_move_size_end(h),
            Msg::DisplayChanged => self.on_display_changed(),
            Msg::TaskbarCreated => self.on_taskbar_created(),
            Msg::VerifyLayout(g) => {
                if g == self.layout_gen {
                    let hidden: Vec<isize> = self.journal.data.cloaked.iter().copied().collect();
                    self.rehide(&hidden);
                    self.verify_rounds = self.verify_rounds.saturating_add(1);
                    let mut again = false;
                    for i in 0..self.mons.len() {
                        let ws = self.mons[i].ws;
                        // windows that did not shrink to their cell have a minimum size
                        let (learned, later) = self.learn_min_sizes(ws);
                        self.apply_layout(ws, true);
                        again |= learned || later;
                    }
                    if again && self.verify_rounds < 8 {
                        msg::send_later(Duration::from_millis(400), Msg::VerifyLayout(self.layout_gen));
                    }
                }
            }
            Msg::GameCheck => self.update_game_mode(),
            Msg::Tick => self.on_tick(),
            Msg::RetryHide => self.retry_hide(),
            Msg::SubmapIdle(g) => self.on_submap_idle(g),
            Msg::Shutdown => self.running = false,
            Msg::Ipc(r) => self.on_ipc(r),
            _ => {}
        }
    }

    /// Process a batch of messages and recompute the layout once.
    pub fn handle_batch(&mut self, batch: Vec<Msg>) {
        for m in batch {
            self.handle(m);
            if !self.running {
                return;
            }
        }
        crate::stall::step("layout");
        self.flush();
        crate::stall::step("state");
        self.dump_state();
        self.publish_state();
        self.send_replies();
        self.update_mode_note();
        crate::stall::step("border");
        self.update_border();
        crate::stall::step("opacity");
        self.update_opacity();
    }

    /// Transparency of unfocused windows (`[effects] inactive_opacity`, `opacity_*` rules).
    /// These stay opaque: the focused window, fullscreen windows, apps in `opacity_ignore` and
    /// windows with the `no_opacity` rule; in game mode, all of them. Windows the animator is fading in are left alone.
    fn update_opacity(&mut self) {
        // fade-in finished: the window keeps its final alpha (alpha_now), then is treated like the rest
        self.ramping.retain(|h| anim::fading(*h));
        let mut want: BTreeMap<isize, u8> = BTreeMap::new();
        let fg = win::foreground();
        let focused = self.focused_window();
        let visible: Vec<usize> = self.mons.iter().map(|m| m.ws).collect();
        for (&h, w) in &self.wins {
            let shown = (visible.contains(&w.ws) && !self.groups.is_hidden(h))
                || (self.scratch_shown && self.scratch.contains(&h));
            if !shown || w.minimized || self.ramping.contains(&h) {
                continue;
            }
            let a = self.alpha_for(h, w, h == fg || Some(h) == focused);
            if a < 255 {
                want.insert(h, a);
            }
        }
        let had: Vec<isize> = self.journal.data.faded.keys().copied().filter(|h| !self.ramping.contains(h)).collect();
        // restore windows that no longer need transparency
        let back: Vec<isize> = had.iter().copied().filter(|h| !want.contains_key(h)).collect();
        for &h in &back {
            if let Some(orig) = self.journal.data.faded.get(&h).copied()
                && win::exists(h)
            {
                win::unfade(h, &orig);
            }
            self.alpha_now.remove(&h);
        }
        self.journal.remove_faded(&back);
        for (h, alpha) in want {
            if let Some(orig) = self.journal.data.faded.get(&h).copied() {
                if self.alpha_now.get(&h) != Some(&alpha) && win::set_alpha(h, &orig, alpha) {
                    self.alpha_now.insert(h, alpha);
                }
                continue;
            }
            // journal it right away: after a crash the guard restores the window's transparency
            if let Some(orig) = win::fade(h, alpha) {
                self.journal.add_faded(h, orig);
                self.alpha_now.insert(h, alpha);
            } else {
                log::debug(format!("window {h:#x}: paints itself (UpdateLayeredWindow), no transparency"));
            }
        }
    }

    /// Border: DWM color around the focused window (`[border]`, `[decor] active_border`), the color
    /// of unfocused windows (`[decor] inactive_border`) or the overlay border (`[decor.border]`).
    fn update_border(&mut self) {
        let t = crate::theme::current();
        let d = &self.cfg.decor;
        let overlay_mode = d.border_mode(&t) == BorderMode::Overlay;
        let fg = win::foreground();
        let active = if self.cfg.border.enabled {
            if self.scratch_shown && self.scratch.contains(&fg) {
                Some(fg)
            } else {
                self.focused_window().filter(|h| *h == fg)
            }
        } else {
            None
        };
        let rule_decor = |h: isize| self.rule_of(h).and_then(|r| r.decor.as_ref());
        let no_border = |h: isize| self.rule_of(h).is_some_and(|r| r.no_border);
        let base = d.base(&t);
        let inactive =
            if overlay_mode { d.overlay_inactive(&t).or(base.inactive_border.clone()) } else { base.inactive_border.clone() };
        let rule_inactive =
            |w: &Window| w.rule.as_ref().and_then(|r| r.decor.as_ref()).is_some_and(|d| d.inactive_border.is_some());
        let mut want: HashMap<isize, u32> = HashMap::new();
        if inactive.is_some() || self.wins.values().any(rule_inactive) {
            for &h in self.wins.keys() {
                if Some(h) == active || no_border(h) {
                    continue;
                }
                if let Some(c) = rule_decor(h).and_then(|d| d.inactive_border.as_ref()).or(inactive.as_ref()) {
                    want.insert(h, crate::decor::colorref(&t, c));
                }
            }
        }
        let active_rule = active.and_then(rule_decor).and_then(|d| d.active_border.clone());
        if let Some(h) = active
            && !overlay_mode
            && !no_border(h)
        {
            let c = active_rule
                .as_ref()
                .or(base.active_border.as_ref())
                .map(|c| crate::decor::colorref(&t, c))
                .or_else(|| self.cfg.border.colorref());
            if let Some(c) = c {
                want.insert(h, c);
            }
        }
        // overlay border: only around the visible focused window, not in game mode and not fullscreen
        let ov = active.filter(|&h| {
            overlay_mode
                && !no_border(h)
                && !hook::GAME.load(Ordering::Relaxed)
                && !hook::PAUSED.load(Ordering::Relaxed)
                && !win::minimized(h)
                && !self.wins.get(&h).is_some_and(|w| self.ws[w.ws].fullscreen == Some(h))
                && !win::frame_rect(h).is_some_and(|r| {
                    self.mons.get(self.monitor_of_rect(&r)).is_some_and(|m| win::self_fullscreen(h, &m.info.rect))
                })
        });
        let ov = ov.map(|h| (h, d.overlay_style(&t, active_rule.as_ref())));
        // title bars: the focused one gets its colors, the one that lost the focus the inactive ones
        if self.caption_focus != active {
            let before = std::mem::replace(&mut self.caption_focus, active);
            for h in [before, active].into_iter().flatten() {
                if self.wins.contains_key(&h) {
                    self.apply_decor(h);
                }
            }
        }
        let gone: Vec<isize> = self.borders.keys().copied().filter(|h| !want.contains_key(h)).collect();
        for h in gone {
            self.borders.remove(&h);
            if win::exists(h) {
                win::set_border(h, None);
            }
        }
        for (h, c) in want {
            if self.borders.get(&h) != Some(&c) {
                // into the journal: after a crash the guard restores the system color
                self.journal.add_decor(h, dwm::Attrs { border: Some(dwm::COLOR_DEFAULT), ..Default::default() });
                win::set_border(h, Some(c));
                self.borders.insert(h, c);
            }
        }
        overlay::set(ov);
    }

    // ---------- scratchpad ----------

    /// Move the focused window to the scratchpad.
    fn cmd_move_to_scratchpad(&mut self) {
        let fg = win::foreground();
        let Some(c) = self.focused_window().filter(|h| *h == fg).or_else(|| self.focused_window()) else { return };
        let ws = self.wins[&c].ws;
        log::info(format!("scratchpad: + {c:#x} [{}]", self.wins[&c].exe));
        self.detach(c);
        self.wins.remove(&c);
        self.mins.remove(&c);
        self.targets.remove(&c);
        self.scratch.retain(|h| *h != c);
        self.scratch.push(c);
        self.dirty.insert(ws);
        if self.scratch_shown {
            self.place_scratch(c);
        } else {
            self.cloak(&[c]);
            self.suppress_follow();
            self.focus_ws(ws, false);
        }
    }

    fn place_scratch(&mut self, h: isize) {
        let a = self.tile_area(self.focused_mon);
        let (w, hh) = (a.w * 6 / 10, a.h * 7 / 10);
        let (cx, cy) = a.center();
        if win::minimized(h) {
            win::restore(h);
        }
        win::place(h, Rect::new(cx - w / 2, cy - hh / 2, w, hh));
        win::raise(h);
    }

    /// Show / hide the scratchpad on the focused monitor.
    fn cmd_scratchpad(&mut self) {
        self.scratch.retain(|h| win::exists(*h));
        if self.scratch.is_empty() {
            self.scratch_shown = false;
            log::info("scratchpad is empty (Alt+Shift+S puts a window there)");
            return;
        }
        if self.scratch_shown {
            self.scratch_shown = false;
            let all = self.scratch.clone();
            self.cloak(&all);
            self.suppress_follow();
            let cur = self.current_ws();
            self.focus_ws(cur, false);
        } else {
            self.scratch_shown = true;
            let all = self.scratch.clone();
            self.uncloak(&all);
            for &h in &all {
                self.place_scratch(h);
            }
            if let Some(&last) = all.last() {
                win::focus(last);
            }
        }
    }

    /// Return a window from the scratchpad to a workspace.
    fn unscratch(&mut self, h: isize, ws: usize) {
        self.scratch.retain(|x| *x != h);
        if self.journal.data.cloaked.contains(&h) {
            self.uncloak(&[h]);
        }
        if self.scratch.is_empty() {
            self.scratch_shown = false;
        }
        self.manage(h, Some(ws), false);
        if self.wins.contains_key(&h) {
            self.dirty.insert(ws);
            if self.is_visible_ws(ws) {
                self.focus_window(h, false);
            } else {
                self.cloak(&[h]);
            }
        }
    }

    /// State for the bar and dock. Broadcast only when it has changed.
    fn ipc_state(&self) -> ipc::State {
        let fg = self.focused_window().filter(|h| self.wins.get(h).map(|w| self.is_visible_ws(w.ws)).unwrap_or(false));
        ipc::State {
            monitors: self
                .mons
                .iter()
                .enumerate()
                .map(|(i, m)| ipc::MonState {
                    device: m.info.device.clone(),
                    name: m.info.name.clone(),
                    rect: m.info.rect,
                    ws: m.ws + 1,
                    focused: i == self.focused_mon,
                })
                .collect(),
            workspaces: (0..WORKSPACES)
                .map(|i| {
                    let mut hs = self.ws_windows(i);
                    hs.sort();
                    ipc::WsState {
                        n: i + 1,
                        windows: hs
                            .iter()
                            .filter_map(|h| {
                                self.wins.get(h).map(|w| ipc::WinState {
                                    hwnd: *h,
                                    exe: w.exe.clone(),
                                    floating: w.floating,
                                    minimized: w.minimized,
                                })
                            })
                            .collect(),
                        focus: self.ws[i].focus,
                        fullscreen: self.ws[i].fullscreen.is_some(),
                    }
                })
                .collect(),
            focused: fg,
            paused: hook::PAUSED.load(Ordering::Relaxed),
            game: hook::GAME.load(Ordering::Relaxed),
            scratch: self.scratch.clone(),
            scratch_shown: self.scratch_shown,
            submap: hook::active_submap(),
            groups: self.group_states(),
        }
    }

    fn publish_state(&mut self) {
        let s = self.ipc_state();
        if self.last_state.as_ref() != Some(&s) {
            ipc::broadcast(&ipc::Event::State(s.clone()));
            self.last_state = Some(s);
        }
    }

    fn on_ipc(&mut self, r: ipc::Request) {
        match r {
            ipc::Request::Hello { pid } => {
                log::info(format!("shell connected, pid {pid}"));
                self.shell_pid = pid;
                self.last_state = None; // let it receive a fresh state
            }
            ipc::Request::Command { cmd, monitor } => match crate::config::parse_command(&cmd) {
                Ok(c) => {
                    if let Some(m) = monitor.and_then(|m| m.checked_sub(1)).filter(|m| *m < self.mons.len()) {
                        self.focused_mon = m;
                    }
                    self.command(c)
                }
                Err(e) => log::warn(format!("IPC: {e}")),
            },
            ipc::Request::Focus { hwnd } => self.cmd_focus_hwnd(hwnd),
            ipc::Request::Close { hwnd } => {
                if self.wins.contains_key(&hwnd) {
                    win::close(hwnd);
                }
            }
            ipc::Request::Launching { x, y } => {
                let mon = self.monitor_at(x, y).unwrap_or(self.focused_mon);
                self.note_launch(mon);
            }
            // handled on the IPC thread (src/folders.rs), never gets here
            ipc::Request::FindFolders { .. } | ipc::Request::FindFiles { .. } => {}
            ipc::Request::Call { id, cmd, client } => self.on_call(client, id, &cmd),
            // handled on the IPC thread
            ipc::Request::Subscribe { .. } => {}
        }
    }

    /// Show a specific window (click in the dock / bar).
    fn cmd_focus_hwnd(&mut self, h: isize) {
        if !win::exists(h) {
            return;
        }
        if win::minimized(h) {
            win::restore(h);
        }
        self.show_tab(h);
        match self.wins.get(&h).map(|w| w.ws) {
            Some(ws) if !self.is_visible_ws(ws) => {
                self.ws[ws].focus = Some(h);
                self.switch_ws(ws);
            }
            Some(ws) => {
                // a click on a tab strip: the mouse is already on that monitor
                let (x, y) = win::cursor_pos();
                let warp = self.monitor_at(x, y) != self.ws_monitor(ws);
                self.focus_window(h, warp)
            }
            None => {
                win::focus(h);
            }
        }
    }

    /// Allow the shell to take focus (launcher): we have the right to, since we just received a key.
    fn allow_shell_foreground(&self) {
        if self.shell_pid != 0 {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(self.shell_pid);
            }
        }
    }

    /// For automated tests: TESSEL_STATE_DUMP=path; after every batch the state is written there.
    fn dump_state(&self) {
        let Some(path) = crate::config::test_var("TESSEL_STATE_DUMP") else { return };
        let mons: Vec<serde_json::Value> = self
            .mons
            .iter()
            .map(|m| serde_json::json!({"device": m.info.device, "name": m.info.name, "rect": m.info.rect, "ws": m.ws + 1}))
            .collect();
        let ws: Vec<serde_json::Value> = self
            .ws
            .iter()
            .enumerate()
            .map(|(i, w)| {
                serde_json::json!({
                    "n": i + 1,
                    "tiled": w.tree.leaves(),
                    "floating": w.floating,
                    "focus": w.focus,
                    "fullscreen": w.fullscreen,
                    "layout": self.ws_layout(i).name(),
                })
            })
            .collect();
        let v = serde_json::json!({
            "focused_mon": self.focused_mon + 1,
            "mons": mons,
            "ws": ws,
            "targets": self.targets.iter().map(|(h, r)| (h.to_string(), *r)).collect::<HashMap<String, Rect>>(),
            "cloaked": self.journal.data.cloaked,
            "groups": self.group_states(),
            "game": hook::GAME.load(Ordering::Relaxed),
        });
        let tmp = std::path::PathBuf::from(&path).with_extension("tmp");
        if std::fs::write(&tmp, v.to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    // ---------- taskbar and shutdown ----------

    pub fn hide_taskbar(&mut self) {
        let orig = taskbar::autohide_state();
        let keep = self.journal.data.orig_autohide.or(Some(orig));
        self.journal.set_taskbar(true, keep);
        taskbar::hide();
    }

    fn restore_taskbar(&mut self) {
        taskbar::restore(self.journal.data.orig_autohide);
        self.journal.set_taskbar(false, None);
    }

    /// Restores everything: shows all windows and the taskbar, marks the journal clean.
    pub fn shutdown(&mut self) {
        log::info("shutdown: restoring windows and taskbar");
        ipc::broadcast(&ipc::Event::Quit);
        overlay::set(None);
        anim::cancel_all();
        let faded: Vec<(isize, win::Opacity)> = self.journal.data.faded.iter().map(|(h, o)| (*h, *o)).collect();
        for (h, orig) in &faded {
            if win::exists(*h) {
                win::unfade(*h, orig);
            }
        }
        // DWM decoration and border colors: back to how they were before us
        let decor: Vec<(isize, dwm::Attrs)> = self.journal.data.decor.iter().map(|(h, a)| (*h, *a)).collect();
        for (h, orig) in &decor {
            if win::exists(*h) {
                dwm::restore(*h, orig);
            }
        }
        self.borders.clear();
        self.decor_on.clear();
        let all: Vec<isize> = self.journal.data.cloaked.iter().copied().collect();
        self.uncloak(&all);
        if self.journal.data.taskbar_hidden {
            taskbar::restore(self.journal.data.orig_autohide);
        }
        self.journal.mark_clean();
    }

    pub fn show_all_initial(&mut self) {
        for i in 0..self.mons.len() {
            let ws = self.mons[i].ws;
            self.dirty.insert(ws);
        }
        self.flush();
    }
}

fn last_input_age_ms() -> u64 {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut li = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        if !GetLastInputInfo(&mut li).as_bool() {
            return u64::MAX;
        }
        let now = windows::Win32::System::SystemInformation::GetTickCount();
        now.wrapping_sub(li.dwTime) as u64
    }
}

/// Monitor from a config description: "primary", a number ("1" is the primary, then left to right)
/// or part of the device name ("DISPLAY2").
fn resolve_monitor(mons: &[Monitor], spec: &str) -> Option<usize> {
    let spec = spec.trim();
    if spec.eq_ignore_ascii_case("primary") {
        return mons.iter().position(|m| m.info.primary);
    }
    if let Ok(n) = spec.parse::<usize>() {
        return (n >= 1 && n <= mons.len()).then(|| n - 1);
    }
    // the model ("DELL U2720Q") or the device ("DISPLAY2"), a part is enough
    mons.iter().position(|m| monitors::name_matches(spec, &m.info))
}

/// Initial monitor workspaces: first the ones pinned to the monitor, then free ones in order.
fn initial_workspaces(mons: &[Monitor], pinned: &[Option<String>; 9]) -> Vec<usize> {
    let pin = |w: usize| pinned[w].as_deref().map(|spec| resolve_monitor(mons, spec));
    let mut used = [false; WORKSPACES];
    let mut out = vec![];
    for i in 0..mons.len() {
        let ws = (0..WORKSPACES)
            .find(|&w| !used[w] && pin(w) == Some(Some(i)))
            .or_else(|| (0..WORKSPACES).find(|&w| !used[w] && matches!(pin(w), None | Some(None))))
            .or_else(|| (0..WORKSPACES).find(|&w| !used[w]))
            .unwrap_or(0);
        used[ws] = true;
        out.push(ws);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(device: &str, x: i32, primary: bool) -> Monitor {
        Monitor {
            info: MonitorInfo {
                device: device.into(),
                name: String::new(),
                id: device.into(),
                rect: Rect::new(x, 0, 1920, 1080),
                work: Rect::new(x, 0, 1920, 1040),
                primary,
                dpi: 96,
            },
            ws: 0,
        }
    }

    #[test]
    fn monitors_resolve_by_name_number_primary() {
        let ms = [mon(r"\\.\DISPLAY2", 0, true), mon(r"\\.\DISPLAY1", -1920, false)];
        assert_eq!(resolve_monitor(&ms, "primary"), Some(0));
        assert_eq!(resolve_monitor(&ms, "2"), Some(1));
        assert_eq!(resolve_monitor(&ms, "3"), None);
        assert_eq!(resolve_monitor(&ms, "display1"), Some(1));
        assert_eq!(resolve_monitor(&ms, "HDMI"), None);
        // by the model, a part of it, any case
        let mut ms = ms;
        ms[0].info.name = "Q24G4".into();
        ms[1].info.name = "DELL U2720Q".into();
        assert_eq!(resolve_monitor(&ms, "u2720"), Some(1));
        assert_eq!(resolve_monitor(&ms, "Q24G4"), Some(0));
        assert_eq!(resolve_monitor(&ms, " "), None);
    }

    #[test]
    fn start_workspaces_respect_pins() {
        let ms = [mon("A", 0, true), mon("B", 1920, false)];
        let none: [Option<String>; 9] = Default::default();
        assert_eq!(initial_workspaces(&ms, &none), vec![0, 1]);
        // 1 and 2 are pinned to the second monitor; the first one takes the first free unpinned
        let mut p = none.clone();
        p[0] = Some("2".into());
        p[1] = Some("2".into());
        assert_eq!(initial_workspaces(&ms, &p), vec![2, 0]);
    }
}
