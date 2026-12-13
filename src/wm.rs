//! Стан віконного менеджера. Живе в одному потоці; всі інші потоки лише шлють `Msg`.
//! Обробник вичитує всю чергу, змінює модель, а розкладку робить один раз наприкінці.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::cloak::Cloaker;
use crate::config::{Command, Config, Rule, RuleAction};
use crate::decor::{BorderMode, OpenStyle, WsStyle, dwm, overlay};
use crate::geom::Rect;
use crate::journal::Journal;
use crate::layout::{self, Dir, LayoutKind, Tree};
use crate::monitors::{self, MonitorInfo};
use crate::msg::{self, Msg};
use crate::hooks::{self, HookEvent};
use crate::{anim, hook, ipc, launch, log, taskbar, win};

/// Команди для скриптів (tessel-msg, підмапи): src/wm/script.rs.
mod script;

pub const WORKSPACES: usize = 9;

#[derive(Debug, Clone)]
pub struct Window {
    pub ws: usize,
    pub floating: bool,
    pub minimized: bool,
    pub exe: String,
    /// Правило, що збіглося, коли вікно взяли під керування (оновлюється при перечитуванні конфігу).
    pub rule: Option<Rule>,
}

#[derive(Debug, Default)]
pub struct Workspace {
    pub tree: Tree,
    pub floating: Vec<isize>,
    pub focus: Option<isize>,
    pub fullscreen: Option<isize>,
    /// Розкладка, вибрана командою `layout` (інакше — з конфігу).
    pub layout: Option<LayoutKind>,
    /// Частка і кількість головних вікон, змінені командами (інакше — з конфігу).
    pub master_ratio: Option<f32>,
    pub master_count: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct Monitor {
    pub info: MonitorInfo,
    pub ws: usize,
}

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
    /// Мінімальні розміри вікон, які не стискаються до своєї клітинки.
    mins: layout::Mins,
    /// Куди ми поставили кожне тайлове вікно в останній розкладці.
    targets: HashMap<isize, Rect>,
    layout_gen: u64,
    /// Скільки разів уже перевіряли «ще не готове» вікно.
    pending: HashMap<isize, u8>,
    /// Монітор (ім'я пристрою) → воркспейс, щоб повернути той самий після перепідключення.
    mon_memory: HashMap<String, usize>,
    /// Воркспейс → монітор (ім'я пристрою), на якому він востаннє був показаний: там він і «живе».
    home: Vec<Option<String>>,
    /// Поки не минув цей час, не стрибаємо на воркспейс вікна, яке Windows сама активувала.
    suppress_follow_until: Instant,
    last_rehook: Instant,
    /// Справжнє вікно таскбару Провідника: TaskbarCreated розсилають і чужі (наш трей теж),
    /// а перезапуск — лише коли це вікно змінилось.
    explorer_tray: isize,
    /// Процес оболонки (бар/док/лаунчер) — йому дозволяємо брати фокус.
    shell_pid: u32,
    /// Останній розісланий оболонці стан.
    last_state: Option<ipc::State>,
    /// Вікна, яким ми пофарбували рамку DWM, і яким кольором.
    borders: HashMap<isize, u32>,
    /// Атрибути DWM (кути, заголовок, фон), які ми поставили вікнам.
    decor_on: HashMap<isize, dwm::Attrs>,
    /// Scratchpad: вікна поза воркспейсами, сховані, поки не покличеш.
    scratch: Vec<isize>,
    scratch_shown: bool,
    /// Альфа, з якою зараз затемнене кожне вікно (оригінал — у журналі).
    alpha_now: HashMap<isize, u8>,
    /// Вікна, чию прозорість зараз веде аніматор (поява, перемикання воркспейсу).
    ramping: BTreeSet<isize>,
    /// Нові тайлові вікна, які ще треба показати анімацією появи.
    opening: HashSet<isize>,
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
            layout_gen: 0,
            pending: HashMap::new(),
            mon_memory: HashMap::new(),
            home: vec![None; WORKSPACES],
            suppress_follow_until: Instant::now(),
            last_rehook: Instant::now(),
            explorer_tray: taskbar::explorer_tray().map(win::val).unwrap_or(0),
            shell_pid: 0,
            last_state: None,
            borders: HashMap::new(),
            decor_on: HashMap::new(),
            scratch: vec![],
            scratch_shown: false,
            alpha_now: HashMap::new(),
            ramping: BTreeSet::new(),
            opening: HashSet::new(),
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
                "монітор {} {:?} dpi {} → воркспейс {}",
                m.info.device,
                m.info.rect,
                m.info.dpi,
                m.ws + 1
            ));
        }
        wm
    }

    // ---------- запити ----------

    fn ws_monitor(&self, ws: usize) -> Option<usize> {
        self.mons.iter().position(|m| m.ws == ws)
    }

    /// Монітор `mon` показує воркспейс `ws`; відтепер `ws` «живе» на цьому моніторі.
    fn set_mon_ws(&mut self, mon: usize, ws: usize) {
        let changed = self.mons[mon].ws != ws;
        self.mons[mon].ws = ws;
        if changed {
            hooks::emit(&self.cfg.hooks, HookEvent::Workspace { ws: ws + 1, monitor: mon + 1 });
        }
        self.home[ws] = Some(self.mons[mon].info.device.clone());
    }

    /// Монітор, за яким воркспейс закріплений у конфігу (`[workspaces]`).
    fn pinned_mon(&self, ws: usize) -> Option<usize> {
        self.cfg.pinned[ws].as_deref().and_then(|spec| resolve_monitor(&self.mons, spec))
    }

    /// Де має з'явитися схований воркспейс: закріплений монітор, інакше — його монітор,
    /// якщо в ньому є вікна. Порожній воркспейс ніде не живе (як в i3) — `None`.
    fn home_mon(&self, ws: usize) -> Option<usize> {
        self.pinned_mon(ws).or_else(|| {
            if self.ws_windows(ws).is_empty() {
                return None;
            }
            let dev = self.home[ws].as_deref()?;
            self.mons.iter().position(|m| m.info.device == dev)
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

    /// Відступи (внутрішній, зовнішній) у фізичних px для воркспейсу `ws` на моніторі `mon`:
    /// перевизначення для воркспейсу / монітора і smart_gaps (одне тайлове вікно — без відступів).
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

    /// Розкладка воркспейсу: вибрана командою або з конфігу.
    fn ws_layout(&self, ws: usize) -> LayoutKind {
        self.ws[ws].layout.unwrap_or_else(|| self.cfg.layout.kind_for(ws))
    }

    /// (частка, кількість) головних вікон розкладки master.
    fn master_params(&self, ws: usize) -> (f32, usize) {
        let s = &self.ws[ws];
        (
            s.master_ratio.unwrap_or(self.cfg.layout.master_ratio).clamp(0.1, 0.9),
            s.master_count.unwrap_or(self.cfg.layout.master_count).clamp(1, 9),
        )
    }

    /// Правило вікна (якщо є).
    fn rule_of(&self, h: isize) -> Option<&Rule> {
        self.wins.get(&h).and_then(|w| w.rule.as_ref())
    }

    /// Робоча область монітора для тайлів (з відступами і резервом під бар/док).
    fn tile_area(&self, mon: usize) -> Rect {
        self.tile_area_ws(mon, self.mons[mon].ws)
    }

    /// Те саме для воркспейсу `ws` на моніторі `mon` (його власні відступи, навіть якщо він схований).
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
        // мінімізовані тайлові вікна не в дереві, але теж належать воркспейсу
        let extra: Vec<isize> =
            self.wins.iter().filter(|(h, x)| x.ws == ws && x.minimized && !v.contains(h)).map(|(h, _)| *h).collect();
        v.extend(extra);
        v
    }

    /// Активне кероване вікно: передній план, якщо він наш і видимий, інакше фокус воркспейсу.
    fn focused_window(&self) -> Option<isize> {
        let fg = win::foreground();
        if let Some(w) = self.wins.get(&fg)
            && self.is_visible_ws(w.ws)
        {
            return Some(fg);
        }
        self.ws[self.current_ws()].focus.filter(|h| self.wins.contains_key(h))
    }

    // ---------- приховування ----------

    fn cloak(&mut self, hs: &[isize]) {
        if hs.is_empty() {
            return;
        }
        self.journal.add_cloaked(hs);
        let mut failed = vec![];
        for &h in hs {
            if let Err(e) = self.cloaker.set(h, true) {
                log::warn(format!("не вдалося сховати {h:#x}: {e}"));
                failed.push(h);
            }
        }
        self.journal.remove_cloaked(&failed);
    }

    fn uncloak(&mut self, hs: &[isize]) {
        if hs.is_empty() {
            return;
        }
        for &h in hs {
            if let Err(e) = self.cloaker.set(h, false)
                && win::exists(h)
            {
                log::warn(format!("не вдалося показати {h:#x}: {e}"));
            }
        }
        self.journal.remove_cloaked(hs);
    }

    // ---------- керування вікнами ----------

    /// Початкове сканування: беремо вже відкриті вікна на воркспейси їхніх моніторів.
    pub fn scan(&mut self) {
        let mut list = win::top_level_windows();
        list.reverse(); // знизу вгору: найвище вікно додається останнім і стає фокусом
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
        log::info(format!("під керуванням {} вікон", self.wins.len()));
    }

    /// Спроба взяти вікно під керування. `ws_hint` — куди покласти (за замовчуванням поточний).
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
                        let delay = 150u64 << *n; // 300, 600, 1200, 2400 мс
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
        let mut ws = ws_hint.unwrap_or_else(|| self.current_ws());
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
            } else if let Some(m) = r.monitor.as_deref().and_then(|spec| resolve_monitor(&self.mons, spec)) {
                ws = self.mons[m].ws;
            }
        }
        let minimized = win::minimized(h);
        // `retry` — вікно щойно з'явилось (а не початкове сканування / повернення зі scratchpad):
        // лише таким застосовуємо геометрію з правила, повний екран і анімацію появи
        let new = retry;
        log::debug(format!(
            "керую {h:#x} [{}] «{}» {} → ws {}{}",
            info.exe,
            info.title,
            info.class,
            ws + 1,
            if floating { " (плаваюче)" } else { "" }
        ));
        hooks::emit(&self.cfg.hooks, HookEvent::Open { hwnd: h, exe: info.exe.clone(), title: info.title.clone() });
        self.wins.insert(h, Window { ws, floating, minimized, exe: info.exe, rule: rule.clone() });
        self.attach(h, ws, None);
        if new && !minimized && rule.as_ref().is_some_and(|r| r.fullscreen) {
            self.ws[ws].fullscreen = Some(h);
        }
        self.apply_decor(h);
        let visible = self.is_visible_ws(ws);
        if !visible {
            self.cloak(&[h]);
        }
        if !new || minimized {
            return;
        }
        let mut geom = if floating { rule.as_ref().and_then(|r| self.rule_rect(h, ws, r)) } else { None };
        let no_anim = rule.as_ref().is_some_and(|r| r.no_anim);
        if visible && !no_anim && self.cfg.decor.animations.open.style != OpenStyle::None {
            if !floating {
                // тайлове — анімація стартує, коли розкладка дасть йому місце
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
    }

    /// Розмір і позиція плаваючого вікна з правила (`size`, `position`) на моніторі воркспейсу.
    /// Розмір без позиції — по центру; позиція без розміру — розмір як є.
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

    // ---------- анімації появи, прозорість ----------

    /// Налаштувати аніматор переміщення з конфігу.
    fn apply_anim_cfg(&self) {
        let s = self.cfg.decor.animations.move_spec(self.cfg.effects.animation_ms);
        anim::set_curve(s.curve);
        anim::set_duration(s.ms);
    }

    /// Прозорість, яку має мати кероване вікно (255 — непрозоре): `[effects]` і правило вікна.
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

    /// Підготувати проявлення вікна: воно одразу стає прозорим (у журнал — як було),
    /// далі альфу до `end` веде аніматор. None — вікно не можна зробити прозорим.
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
        // коли проявлення скінчиться — пачка, щоб update_opacity підхопив вікно
        msg::send_later(Duration::from_millis(spec.ms as u64 + 50), Msg::GameCheck);
        Some(anim::Fade { orig, from: 0, to: end, spec })
    }

    /// Анімація з проявленням; якщо аніматор не взяв вікно — альфа одразу кінцева.
    /// true — до `to` вікно доведе аніматор.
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

    /// Анімація появи вікна, яке має стати в `to`. true — до `to` його доведе аніматор.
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

    /// Анімація перемикання воркспейсу `old` → `new` на моніторі `mon`: вікна `show`
    /// (уже на своїх місцях і ще сховані) проявляються і, для "slide", заїжджають збоку.
    /// Закінчується рівно там, де вікна стали б без анімації.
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
                // заїзд лише разом із проявленням (інакше видно стрибок на старт): вікна, що вже
                // шаруваті самі по собі (можуть малювати себе через UpdateLayeredWindow), — без анімації
                self.animate_in(h, Some(Rect::new(to.x + dx, to.y + dy, to.w, to.h)), Some(to), spec, spec, end);
            }
        }
        if spec.ms > 300 {
            // перевірка розкладки пропускає вікна, що ще летять — перевіримо ще раз після анімації
            msg::send_later(Duration::from_millis(spec.ms as u64 + 60), Msg::VerifyLayout(self.layout_gen));
        }
    }

    /// Атрибути DWM вікна (кути, заголовок, фон) за `[decor]` і правилом. Ставить лише те,
    /// що змінилось; що більше не потрібно — повертає як було. Оригінали — у журнал до зміни.
    fn apply_decor(&mut self, h: isize) {
        let t = crate::theme::current();
        let rule = self.rule_of(h).and_then(|r| r.decor.as_ref());
        let want = self.cfg.decor.for_window(&t, rule).attrs(&t);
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

    /// Вікно більше не кероване: повернути йому оформлення DWM.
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

    /// Додає вікно до структур воркспейсу (дерево або плаваючі).
    fn attach(&mut self, h: isize, ws: usize, target: Option<isize>) {
        // перше вікно на схованому порожньому воркспейсі — він народжується на моніторі, де ти зараз
        let empty = !self.wins.iter().any(|(k, w)| *k != h && w.ws == ws);
        if empty && !self.is_visible_ws(ws) && self.pinned_mon(ws).is_none() {
            self.home[ws] = self.mons.get(self.focused_mon).map(|m| m.info.device.clone());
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

    /// Прибирає вікно зі структур воркспейсу (саме вікно лишається в `wins`).
    fn detach(&mut self, h: isize) {
        let Some(w) = self.wins.get(&h) else { return };
        let ws = w.ws;
        let s = &mut self.ws[ws];
        s.tree.remove(h);
        s.floating.retain(|x| *x != h);
        if s.fullscreen == Some(h) {
            s.fullscreen = None;
        }
        if s.focus == Some(h) {
            s.focus = s.tree.leaves().last().copied().or_else(|| s.floating.last().copied());
        }
        self.targets.remove(&h);
        self.dirty.insert(ws);
    }

    fn unmanage(&mut self, h: isize) {
        if !self.wins.contains_key(&h) {
            return;
        }
        let ws = self.wins[&h].ws;
        let was_foreground = win::foreground() == h || !win::exists(h);
        self.detach(h);
        self.wins.remove(&h);
        self.mins.remove(&h);
        self.forget_decor(h);
        hooks::emit(&self.cfg.hooks, HookEvent::Close { hwnd: h });
        if self.journal.data.cloaked.contains(&h) {
            self.journal.remove_cloaked(&[h]);
        }
        log::debug(format!("більше не керую {h:#x}"));
        // Windows активує «наступне» вікно сама — часто зі схованого воркспейсу. Передаємо фокус самі.
        if was_foreground && self.ws_monitor(ws) == Some(self.focused_mon) {
            self.suppress_follow();
            self.focus_ws(ws, false);
        }
    }

    fn suppress_follow(&mut self) {
        self.suppress_follow_until = Instant::now() + Duration::from_millis(500);
    }

    // ---------- фокус ----------

    fn focus_window(&mut self, h: isize, warp: bool) {
        let Some(w) = self.wins.get(&h) else { return };
        let ws = w.ws;
        let new_mon = self.ws_monitor(ws).unwrap_or(self.focused_mon);
        let mon_changed = new_mon != self.focused_mon;
        self.focused_mon = new_mon;
        self.ws[ws].focus = Some(h);
        if !win::focus(h) {
            log::debug(format!("SetForegroundWindow({h:#x}) відмовив"));
        }
        if warp && mon_changed && self.cfg.general.mouse_follows_focus {
            let r = self.targets.get(&h).copied().or_else(|| win::frame_rect(h));
            if let Some(r) = r {
                let (x, y) = r.center();
                win::set_cursor(x, y);
            }
        }
    }

    /// Фокусує «головне» вікно воркспейсу або робочий стіл, якщо він порожній.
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

    // ---------- розкладка ----------

    fn apply_layout(&mut self, ws: usize, verify: bool) {
        let Some(mon) = self.ws_monitor(ws) else { return };
        let mrect = self.mons[mon].info.rect;
        let area = self.tile_area_ws(mon, ws);
        let (inner, _) = self.gaps(mon, ws);
        let rects = match self.ws_layout(ws) {
            LayoutKind::Dwindle => {
                self.ws[ws].tree.reorient(area, inner);
                self.ws[ws].tree.layout_with(area, inner, &self.mins)
            }
            LayoutKind::Master => {
                let (ratio, count) = self.master_params(ws);
                let wins = self.ws[ws].tree.leaves();
                layout::master_layout(&wins, area, inner, ratio, count, self.cfg.layout.master_side)
            }
        };
        let fs = self.ws[ws].fullscreen;
        for (h, r) in &rects {
            if Some(*h) == fs || win::self_fullscreen(*h, &mrect) {
                continue;
            }
            self.place_tile(*h, *r, verify);
            self.targets.insert(*h, *r);
        }
        if let Some(h) = fs {
            if verify && let Some(fr) = win::frame_rect(h) && !fr.near(&mrect, 2) {
                log::info(format!(
                    "вікно {h:#x} [{}] не стало на весь екран ({}x{} @ {},{}) — ставлю в два кроки",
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
        // Плаваючі вікна, що лишились на іншому моніторі після переносу, — у центр цього.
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
            msg::send_later(Duration::from_millis(400), Msg::VerifyLayout(self.layout_gen));
        }
    }

    /// Поставити тайлове вікно в `r`: з анімацією (переміщення або появи), якщо можна.
    fn place_tile(&mut self, h: isize, r: Rect, verify: bool) {
        // при перевірці вікно, що не стало на місце, ставимо в два кроки (див. win::place_split)
        if verify {
            // анімація вже мала закінчитись; якщо ні — перевірка її не перебиває
            if !anim::active(h) {
                win::place_split(h, r);
            }
            return;
        }
        if self.opening.remove(&h) && self.open_anim(h, r) {
            return;
        }
        if self.rule_of(h).is_some_and(|r| r.no_anim) || !anim::start(h, r) {
            win::place(h, r);
        }
    }

    /// Вікна з мінімальним розміром (Claude, Telegram…) не стискаються до своєї клітинки
    /// і налазять на сусідів. Розсуваємо межу дерева так, щоб їм вистачило місця.
    fn learn_min_sizes(&mut self, ws: usize) -> bool {
        let mut changed = false;
        if self.ws[ws].fullscreen.is_some() {
            return false;
        }
        for h in self.ws[ws].tree.leaves() {
            let (Some(target), Some(actual)) = (self.targets.get(&h).copied(), win::frame_rect(h)) else { continue };
            if win::minimized(h) {
                continue;
            }
            let old = self.mins.get(&h).copied().unwrap_or((0, 0));
            let mut new = old;
            if actual.w > target.w + 4 {
                new.0 = new.0.max(actual.w);
            } else if actual.w + 4 >= target.w && target.w < old.0 {
                new.0 = target.w; // стиснулось менше, ніж думали
            }
            if actual.h > target.h + 4 {
                new.1 = new.1.max(actual.h);
            } else if actual.h + 4 >= target.h && target.h < old.1 {
                new.1 = target.h;
            }
            if new != old {
                log::info(format!(
                    "вікно {h:#x} [{}] має мінімальний розмір {}x{} — враховую в розкладці",
                    self.wins.get(&h).map(|w| w.exe.as_str()).unwrap_or("?"),
                    new.0,
                    new.1
                ));
                self.mins.insert(h, new);
                changed = true;
            }
        }
        changed
    }

    fn flush(&mut self) {
        let dirty = std::mem::take(&mut self.dirty);
        for ws in dirty {
            if self.is_visible_ws(ws) {
                self.apply_layout(ws, false);
            }
        }
    }

    // ---------- воркспейси ----------

    /// Alt+N як в i3/Hyprland: воркспейс живе на своєму моніторі.
    /// - уже видно на іншому моніторі → фокус і курсор ідуть туди;
    /// - схований → з'являється на своєму моніторі (закріпленому або де був), фокус туди;
    /// - порожній → відкривається на моніторі, де ти зараз.
    ///
    /// З `workspace_on_current_monitor = true` — тягнемо N на поточний монітор (обмін).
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
                log::info(format!("воркспейс {}: міняю місцями монітори {} і {}", target + 1, mon + 1, other + 1));
                self.set_mon_ws(other, cur);
                self.set_mon_ws(mon, target);
                self.suppress_follow();
                self.apply_layout(cur, false);
                self.apply_layout(target, false);
                self.focus_ws(target, false);
                self.osd(mon);
            } else {
                log::info(format!("воркспейс {} на моніторі {} — фокус туди", target + 1, other + 1));
                self.focus_ws(target, true);
                self.osd(other);
            }
            return;
        }
        let dest = if pull { mon } else { self.home_mon(target).unwrap_or(mon) };
        let old = self.mons[dest].ws;
        log::info(format!("воркспейс {} → {} на моніторі {}", old + 1, target + 1, dest + 1));
        self.set_mon_ws(dest, target);
        self.suppress_follow();
        self.osd(dest);
        // спершу ставимо нові вікна на місця (вони ще сховані), показуємо, потім ховаємо старі
        self.apply_layout(target, false);
        let show = self.ws_windows(target);
        let hide = self.ws_windows(old);
        self.ws_anim(dest, old, target, &show);
        self.uncloak(&show);
        self.cloak(&hide);
        self.focus_ws(target, true);
    }

    /// Перенести поточний воркспейс на сусідній монітор; той віддає свій сюди.
    fn cmd_move_ws_to_monitor(&mut self, dir: Dir) {
        let mon = self.focused_mon;
        let Some(m) = self.mons.get(mon) else { return };
        let Some(dest) = self.monitor_in_dir(m.info.rect, dir) else { return };
        let (a, b) = (self.mons[mon].ws, self.mons[dest].ws);
        log::info(format!("воркспейс {} → монітор {} (а {} → монітор {})", a + 1, dest + 1, b + 1, mon + 1));
        self.set_mon_ws(dest, a);
        self.set_mon_ws(mon, b);
        self.suppress_follow();
        self.apply_layout(a, false);
        self.apply_layout(b, false);
        self.focus_ws(a, true);
        self.osd(dest);
    }

    /// Коротка підказка з номером воркспейсу по центру монітора (поки немає бару).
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
        self.detach(h);
        self.attach(h, target, insert_next_to);
        // фокус на воркспейсі-джерелі не переносимо на нове вікно
        if self.is_visible_ws(target) {
            self.uncloak(&[h]);
        } else {
            self.ws[target].focus = Some(h);
            self.cloak(&[h]);
        }
        if was_visible && self.ws_monitor(from) == Some(self.focused_mon) {
            self.suppress_follow();
            self.focus_ws(from, false);
        }
    }

    // ---------- команди ----------

    /// Прямокутники всіх видимих вікон (для пошуку сусіда в напрямку).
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
            // master: Right / Down — вікно у фокусі ширшає (вища), як у dwindle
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

    /// Воркспейс, до якого стосуються команди розкладки: вікна у фокусі або поточний.
    fn cmd_ws(&self) -> usize {
        self.focused_window().and_then(|h| self.wins.get(&h)).map(|w| w.ws).unwrap_or_else(|| self.current_ws())
    }

    fn cmd_layout(&mut self, kind: Option<LayoutKind>) {
        let ws = self.cmd_ws();
        let next = kind.unwrap_or(match self.ws_layout(ws) {
            LayoutKind::Dwindle => LayoutKind::Master,
            LayoutKind::Master => LayoutKind::Dwindle,
        });
        log::info(format!("воркспейс {}: розкладка {}", ws + 1, next.name()));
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

    /// Alt+[ / ]: попередній / наступний непорожній воркспейс цього монітора
    /// (як `workspace next_on_output` в i3).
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
            log::warn(format!("конфіг: {w}"));
        }
        hook::set_bindings(cfg.bindings.clone());
        hook::set_submaps(cfg.submaps.clone());
        let hide_before = self.cfg.general.hide_taskbar;
        self.cfg = cfg;
        if let Err(e) = crate::theme::apply(&self.cfg) {
            log::warn(format!("тема: {e}"));
        }
        self.apply_anim_cfg();
        // правила й оформлення могли змінитись: оновити їх для вже керованих вікон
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
        log::info(format!("конфіг перечитано ({} клавіш)", self.cfg.bindings.len()));
    }

    fn command(&mut self, c: Command) {
        log::info(format!("команда {c:?} (монітор {}, воркспейс {})", self.focused_mon + 1, self.current_ws() + 1));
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
                    // уже там — повернути на поточний воркспейс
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
            Command::Exec(cmd) => launch::spawn(cmd, self.elevated),
            Command::Launcher => {
                if ipc::clients() == 0 {
                    log::warn("лаунчер: оболонка не запущена");
                }
                self.allow_shell_foreground();
                ipc::broadcast(&ipc::Event::Launcher);
            }
            Command::Reload => self.reload(),
            Command::Pause => {
                let p = !hook::PAUSED.load(Ordering::SeqCst);
                hook::PAUSED.store(p, Ordering::SeqCst);
                hooks::emit(&self.cfg.hooks, HookEvent::Pause(p));
                log::info(if p { "пауза" } else { "продовжую" });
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
            | Command::Notify(_)) => {
                if let Err(e) = self.script_command(c) {
                    log::warn(e);
                }
            }
        }
    }

    // ---------- події ----------

    fn on_foreground(&mut self, h: isize) {
        self.update_game_mode();
        if let Some(w) = self.wins.get(&h) {
            hooks::emit(&self.cfg.hooks, HookEvent::Focus { hwnd: h, exe: w.exe.clone(), title: win::title(h) });
        }
        msg::send_later(Duration::from_millis(1500), Msg::GameCheck);
        if self.scratch.contains(&h) && !self.scratch_shown {
            // Alt+Tab на сховане вікно scratchpad — показуємо scratchpad
            self.cmd_scratchpad();
            return;
        }
        if let Some(w) = self.wins.get(&h) {
            let ws = w.ws;
            if w.minimized {
                return;
            }
            match self.ws_monitor(ws) {
                Some(m) => {
                    self.focused_mon = m;
                    self.ws[ws].focus = Some(h);
                }
                None => {
                    if Instant::now() < self.suppress_follow_until {
                        // Windows активувала сховане вікно сама (після закриття/перемикання) — повертаємо фокус.
                        let cur = self.current_ws();
                        self.focus_ws(cur, false);
                    } else {
                        // Користувач свідомо активував вікно (Alt+Tab, сповіщення) — йдемо за ним.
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
            // робочий стіл охоплює всі монітори — за ним монітор не визначаємо
            self.focused_mon = self.monitor_of_rect(&r);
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
                log::info(format!(
                    "ігровий режим: клавіші пропускаються ([{}] {} «{}», стан {state})",
                    i.exe, i.class, i.title
                ));
            } else {
                log::info("ігровий режим вимкнено");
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
                a.device == b.info.device && a.rect == b.info.rect && a.work == b.info.work && a.dpi == b.info.dpi
            });
        if same {
            return;
        }
        hooks::emit(&self.cfg.hooks, HookEvent::Monitors);
        let old = std::mem::take(&mut self.mons);
        for m in &old {
            self.mon_memory.insert(m.info.device.clone(), m.ws);
        }
        let mut used = BTreeSet::new();
        let mut mons = vec![];
        for info in fresh {
            let keep = old.iter().find(|m| m.info.device == info.device).map(|m| m.ws);
            let remembered = self.mon_memory.get(&info.device).copied();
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
                            && !old.iter().any(|m| m.ws == *w && m.info.device != info.device)
                    })
                })
                .or_else(|| (0..WORKSPACES).find(|w| !used.contains(w)))
                .unwrap_or(0);
            used.insert(ws);
            log::info(format!("монітор {} {:?} dpi {} → воркспейс {}", info.device, info.rect, info.dpi, ws + 1));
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
        // що перестало бути видимим — сховати, що стало — показати
        for m in &old {
            if !self.is_visible_ws(m.ws) {
                let hs = self.ws_windows(m.ws);
                self.cloak(&hs);
            }
        }
        for i in 0..self.mons.len() {
            let ws = self.mons[i].ws;
            if !old.iter().any(|m| m.ws == ws) {
                let hs = self.ws_windows(ws);
                self.uncloak(&hs);
            }
            self.dirty.insert(ws);
        }
    }

    fn on_taskbar_created(&mut self) {
        let now = taskbar::explorer_tray().map(win::val).unwrap_or(0);
        if now == self.explorer_tray {
            // TaskbarCreated розіслав не Провідник (наприклад, трей оболонки) — нічого не сталося
            return;
        }
        self.explorer_tray = now;
        log::warn("Провідник перезапустився");
        self.cloaker.reset();
        if self.cfg.general.hide_taskbar {
            taskbar::hide();
        }
        // тест 3: cloak переживає перезапуск, але перестрахуємось
        let hidden: Vec<isize> =
            (0..WORKSPACES).filter(|w| !self.is_visible_ws(*w)).flat_map(|w| self.ws_windows(w)).collect();
        self.cloak(&hidden);
        self.on_display_changed();
    }

    fn on_tick(&mut self) {
        // вікна, що зникли без події
        let dead: Vec<isize> = self.wins.keys().copied().filter(|h| !win::exists(*h)).collect();
        for h in dead {
            self.unmanage(h);
        }
        if self.cfg.general.hide_taskbar {
            taskbar::hide_windows();
        }
        self.update_game_mode();
        // Windows тихо знімає LL-хук, якщо колбек хоч раз «завис». Перевстановлення без проміжку.
        let idle = last_input_age_ms();
        if hook::since_last_call_ms() > 60_000 && idle < 5_000 && self.last_rehook.elapsed() > Duration::from_secs(60) {
            self.last_rehook = Instant::now();
            hook::reinstall();
        }
    }

    pub fn handle(&mut self, m: Msg) {
        let paused = hook::PAUSED.load(Ordering::Relaxed);
        match m {
            Msg::Command(c) => self.command(c),
            Msg::Shown(h) if !paused => {
                if !self.wins.contains_key(&h) {
                    self.manage(h, None, true);
                    if self.wins.contains_key(&h) && win::foreground() == h {
                        self.on_foreground(h);
                    }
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
                    // Windows зараз активує «наступне» вікно, можливо схованого воркспейсу
                    self.suppress_follow();
                    self.detach(h);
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
                    self.ws[ws].floating.retain(|x| *x != h);
                    self.attach(h, ws, None);
                }
            }
            Msg::MoveSizeEnd(h) if !paused => self.on_move_size_end(h),
            Msg::DisplayChanged => self.on_display_changed(),
            Msg::TaskbarCreated => self.on_taskbar_created(),
            Msg::VerifyLayout(g) => {
                if g == self.layout_gen {
                    for i in 0..self.mons.len() {
                        let ws = self.mons[i].ws;
                        // вікна, що не стиснулись до своєї клітинки, мають мінімальний розмір
                        let learned = self.learn_min_sizes(ws);
                        self.apply_layout(ws, true);
                        if learned {
                            msg::send_later(Duration::from_millis(400), Msg::VerifyLayout(self.layout_gen));
                        }
                    }
                }
            }
            Msg::GameCheck => self.update_game_mode(),
            Msg::Tick => self.on_tick(),
            Msg::Shutdown => self.running = false,
            Msg::Ipc(r) => self.on_ipc(r),
            _ => {}
        }
    }

    /// Обробити пачку повідомлень і один раз перерахувати розкладку.
    pub fn handle_batch(&mut self, batch: Vec<Msg>) {
        for m in batch {
            self.handle(m);
            if !self.running {
                return;
            }
        }
        self.flush();
        self.dump_state();
        self.publish_state();
        self.send_replies();
        self.update_border();
        self.update_opacity();
    }

    /// Прозорість вікон без фокусу (`[effects] inactive_opacity`, правила `opacity_*`).
    /// Непрозорі лишаються: вікно у фокусі, повноекранні, програми з `opacity_ignore` і
    /// правилом `no_opacity`; у режимі гри — усі. Вікна, яких зараз проявляє аніматор, не чіпаємо.
    fn update_opacity(&mut self) {
        // проявлення скінчилось: вікно лишається з кінцевою альфою (alpha_now), далі — як усі
        self.ramping.retain(|h| anim::fading(*h));
        let mut want: BTreeMap<isize, u8> = BTreeMap::new();
        let fg = win::foreground();
        let focused = self.focused_window();
        let visible: Vec<usize> = self.mons.iter().map(|m| m.ws).collect();
        for (&h, w) in &self.wins {
            let shown = visible.contains(&w.ws) || (self.scratch_shown && self.scratch.contains(&h));
            if !shown || w.minimized || self.ramping.contains(&h) {
                continue;
            }
            let a = self.alpha_for(h, w, h == fg || Some(h) == focused);
            if a < 255 {
                want.insert(h, a);
            }
        }
        let had: Vec<isize> = self.journal.data.faded.keys().copied().filter(|h| !self.ramping.contains(h)).collect();
        // повернути тим, кому прозорість більше не потрібна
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
            // одразу в журнал: після аварії охоронець поверне вікну його прозорість
            if let Some(orig) = win::fade(h, alpha) {
                self.journal.add_faded(h, orig);
                self.alpha_now.insert(h, alpha);
            } else {
                log::debug(format!("вікно {h:#x}: малює себе саме (UpdateLayeredWindow) — без прозорості"));
            }
        }
    }

    /// Рамка: колір DWM навколо вікна у фокусі (`[border]`, `[decor] active_border`), колір
    /// вікон без фокусу (`[decor] inactive_border`) або власна рамка-оверлей (`[decor.border]`).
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
        // рамка-оверлей: лише навколо видимого вікна у фокусі, не в грі і не на весь екран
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
        let gone: Vec<isize> = self.borders.keys().copied().filter(|h| !want.contains_key(h)).collect();
        for h in gone {
            self.borders.remove(&h);
            if win::exists(h) {
                win::set_border(h, None);
            }
        }
        for (h, c) in want {
            if self.borders.get(&h) != Some(&c) {
                // у журнал: після аварії охоронець поверне системний колір
                self.journal.add_decor(h, dwm::Attrs { border: Some(dwm::COLOR_DEFAULT), ..Default::default() });
                win::set_border(h, Some(c));
                self.borders.insert(h, c);
            }
        }
        overlay::set(ov);
    }

    // ---------- scratchpad ----------

    /// Сховати вікно у фокусі в scratchpad.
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

    /// Показати / сховати scratchpad на моніторі у фокусі.
    fn cmd_scratchpad(&mut self) {
        self.scratch.retain(|h| win::exists(*h));
        if self.scratch.is_empty() {
            self.scratch_shown = false;
            log::info("scratchpad порожній (Alt+Shift+S — покласти туди вікно)");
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

    /// Повернути вікно зі scratchpad на воркспейс.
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

    /// Стан для бару і доку. Розсилається лише коли змінився.
    fn ipc_state(&self) -> ipc::State {
        let fg = self.focused_window().filter(|h| self.wins.get(h).map(|w| self.is_visible_ws(w.ws)).unwrap_or(false));
        ipc::State {
            monitors: self
                .mons
                .iter()
                .enumerate()
                .map(|(i, m)| ipc::MonState {
                    device: m.info.device.clone(),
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
                log::info(format!("оболонка під'єдналась, pid {pid}"));
                self.shell_pid = pid;
                self.last_state = None; // нехай отримає свіжий стан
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
            // обробляється в потоці IPC (src/folders.rs), сюди не доходить
            ipc::Request::FindFolders { .. } => {}
            ipc::Request::Call { id, cmd, client } => self.on_call(client, id, &cmd),
            // обробляється в потоці IPC
            ipc::Request::Subscribe { .. } => {}
        }
    }

    /// Показати конкретне вікно (клік у доці / барі).
    fn cmd_focus_hwnd(&mut self, h: isize) {
        if !win::exists(h) {
            return;
        }
        if win::minimized(h) {
            win::restore(h);
        }
        match self.wins.get(&h).map(|w| w.ws) {
            Some(ws) if !self.is_visible_ws(ws) => {
                self.ws[ws].focus = Some(h);
                self.switch_ws(ws);
            }
            Some(_) => self.focus_window(h, true),
            None => {
                win::focus(h);
            }
        }
    }

    /// Дозволити оболонці взяти фокус (лаунчер) — у нас він є, бо ми щойно отримали клавішу.
    fn allow_shell_foreground(&self) {
        if self.shell_pid != 0 {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(self.shell_pid);
            }
        }
    }

    /// Для автотестів: TESSEL_STATE_DUMP=шлях — після кожної пачки пишемо туди стан.
    fn dump_state(&self) {
        let Some(path) = std::env::var_os("TESSEL_STATE_DUMP") else { return };
        let mons: Vec<serde_json::Value> = self
            .mons
            .iter()
            .map(|m| serde_json::json!({"device": m.info.device, "rect": m.info.rect, "ws": m.ws + 1}))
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
            "game": hook::GAME.load(Ordering::Relaxed),
        });
        let tmp = std::path::PathBuf::from(&path).with_extension("tmp");
        if std::fs::write(&tmp, v.to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    // ---------- таскбар і завершення ----------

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

    /// Повертає все як було: показує всі вікна, таскбар, позначає журнал чистим.
    pub fn shutdown(&mut self) {
        log::info("завершення: повертаю вікна і таскбар");
        ipc::broadcast(&ipc::Event::Quit);
        overlay::set(None);
        anim::cancel_all();
        let faded: Vec<(isize, win::Opacity)> = self.journal.data.faded.iter().map(|(h, o)| (*h, *o)).collect();
        for (h, orig) in &faded {
            if win::exists(*h) {
                win::unfade(*h, orig);
            }
        }
        // оформлення DWM і кольори рамок — як було до нас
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

/// Монітор за описом з конфігу: "primary", номер ("1" — головний, далі зліва направо)
/// або частина імені пристрою ("DISPLAY2").
fn resolve_monitor(mons: &[Monitor], spec: &str) -> Option<usize> {
    let spec = spec.trim();
    if spec.eq_ignore_ascii_case("primary") {
        return mons.iter().position(|m| m.info.primary);
    }
    if let Ok(n) = spec.parse::<usize>() {
        return (n >= 1 && n <= mons.len()).then(|| n - 1);
    }
    let spec = spec.to_lowercase();
    mons.iter().position(|m| m.info.device.to_lowercase().contains(&spec))
}

/// Стартові воркспейси моніторів: спершу закріплені за монітором, потім вільні по порядку.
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
    }

    #[test]
    fn start_workspaces_respect_pins() {
        let ms = [mon("A", 0, true), mon("B", 1920, false)];
        let none: [Option<String>; 9] = Default::default();
        assert_eq!(initial_workspaces(&ms, &none), vec![0, 1]);
        // 1 і 2 закріплені за другим монітором — перший бере перший вільний незакріплений
        let mut p = none.clone();
        p[0] = Some("2".into());
        p[1] = Some("2".into());
        assert_eq!(initial_workspaces(&ms, &p), vec![2, 0]);
    }
}
