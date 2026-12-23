//! A bar at the top of every monitor (the Cyber Y2K style from the old rice: black glass,
//! HUD corners, chrome italics, icy accent). Reserves its space as an AppBar,
//! so maximized windows and tiling never cover it.
//!
//! The bar is built from modules (`[bar] left / center / right`, see `modules`), and its whole
//! look comes from the theme's `[bar]` style (+ `[style.bar]` from the config). The defaults
//! reproduce the previous bar pixel for pixel.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, PCWSTR, w};

use super::bar_cfg::{BarCfg, BarStyle, Layout, Look, ModCfg};
use super::gfx::{self, Align, Color, Font, Gfx, Paint, RectF, Surface};
use super::icons::Icons;
use super::modules::{self, Action, Button, Icon, Kind, Store};
use super::sysinfo::{self, Net, Snapshot};
use crate::ipc::State;
use crate::monitors::MonitorInfo;
use crate::theme::{ColorRef, Fill, FontSpec, Theme};
use crate::win::{self, val};

pub const WM_APPBAR: u32 = WM_APP + 2;

/// Height of the bar strip at 100% with the default style (see `BarStyle::strip`).
pub const HEIGHT: f32 = 40.0;

pub mod pal {
    use super::Color;
    pub const VOID: Color = Color::hex(0x05070d, 0.92);
    pub const VOID2: Color = Color::hex(0x0c101c, 0.94);
    pub const LINE: Color = Color::hex(0x96beff, 0.18);
    pub const LINE2: Color = Color::hex(0x96beff, 0.32);
    pub const INK: Color = Color::hex(0xe3eaf6, 1.0);
    pub const INK_DIM: Color = Color::hex(0x8592ab, 1.0);
    pub const INK_FAINT: Color = Color::hex(0x465169, 1.0);
    pub const ICE: Color = Color::hex(0x7fe9ff, 1.0);
    pub const ELEC: Color = Color::hex(0x4f7dff, 1.0);
    pub const VIOLET: Color = Color::hex(0x9b6bff, 1.0);
    pub const AMBER: Color = Color::hex(0xffb547, 1.0);
    pub const MAGENTA: Color = Color::hex(0xff3d9a, 1.0);
    pub const WHITE: Color = Color::hex(0xffffff, 1.0);
    pub const CHROME: [(f32, Color); 5] = [
        (0.0, Color::hex(0xffffff, 1.0)),
        (0.34, Color::hex(0xd9e1ee, 1.0)),
        (0.5, Color::hex(0x7d889e, 1.0)),
        (0.66, Color::hex(0xeef3fa, 1.0)),
        (1.0, Color::hex(0xa5b0c4, 1.0)),
    ];
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    /// Module (index in the bar layout).
    Module(usize),
    /// Workspace `n` in the workspaces module (module index, n).
    Cell(usize, usize),
    /// Tray icon (index in the frame's list).
    Tray(usize),
    /// "⌃" — show/hide the rest of the tray icons.
    TrayMore,
}

/// A tray icon to draw.
#[derive(Clone)]
pub struct TrayView {
    pub key: super::tray::Key,
    pub rev: u64,
    pub tip: String,
    pub bmp: Option<windows::Win32::Graphics::Imaging::IWICBitmapSource>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sec {
    Left,
    Center,
    Right,
}

/// A module in this bar's layout.
struct Item {
    name: String,
    kind: Kind,
    sec: Sec,
    /// Defaults for the type + config (behaviour).
    cfg: ModCfg,
    /// Look from the config (applied on top of the theme).
    user_look: Look,
    /// Defaults → theme → config (recomputed when the theme changes).
    look: Look,
}

#[derive(Clone, PartialEq)]
struct Cell {
    n: usize,
    text: String,
    icon: Option<Icon>,
    busy: bool,
    look: Look,
}

#[derive(Clone, PartialEq)]
enum Body {
    Hidden,
    Logo { icon: Option<Icon> },
    Workspaces(Vec<Cell>),
    Scratch(String),
    Title { text: String, hwnd: isize },
    Tray,
    Barcode,
    Clock { time: String, date: String },
    Text { label: String, icon: Option<Icon>, value: String, meter: Option<f32> },
    Spacer,
    Separator,
}

#[derive(Clone, PartialEq)]
struct View {
    body: Body,
    /// Look with states applied.
    look: Look,
    tip: String,
}

/// Data for one frame — compared so we don't repaint when nothing changed.
#[derive(Clone, PartialEq, Default)]
struct Model {
    w: i32,
    h: i32,
    theme: usize,
    views: Vec<View>,
    focused_mon: bool,
    hover: Option<Hit>,
    hidden: bool,
    tray: Vec<(super::tray::Key, u64)>,
    tray_open: bool,
    tray_max: usize,
}

pub struct Bar {
    pub hwnd: HWND,
    pub mon: MonitorInfo,
    /// Windows reported a fullscreen app (ABN_FULLSCREENAPP).
    pub rude: bool,
    s: f32,
    w: i32,
    h: i32,
    surf: Option<Surface>,
    hits: Vec<(RectF, Hit)>,
    pub hover: Option<Hit>,
    last: Option<Model>,
    appbar: bool,
    pub hidden: bool,
    /// Hidden tray icons are expanded.
    pub tray_open: bool,
    /// Tray icon keys from the last frame (Hit::Tray(i) → key).
    pub tray_keys: Vec<super::tray::Key>,
    items: Vec<Item>,
    style: BarStyle,
    /// Theme that `style` and `Item::look` were taken from (kept to compare by pointer).
    theme: Option<Arc<Theme>>,
    bottom: bool,
    exclusive: bool,
}

unsafe extern "system" fn bar_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if let Some(r) = super::bar_message(h, m, wp, lp) {
        return r;
    }
    unsafe { DefWindowProcW(h, m, wp, lp) }
}

fn build_items(cfg: &BarCfg, l: &Layout) -> Vec<Item> {
    let mut v = vec![];
    for (sec, names) in [(Sec::Left, &l.left), (Sec::Center, &l.center), (Sec::Right, &l.right)] {
        for name in names {
            match modules::effective(name, cfg) {
                Some((kind, c)) => v.push(Item {
                    name: name.clone(),
                    kind,
                    sec,
                    cfg: c,
                    user_look: cfg.module_cfg(name).map(|u| u.look.clone()).unwrap_or_default(),
                    look: Look::default(),
                }),
                None => crate::log::warn(format!("bar: unknown module \"{name}\" — skipping")),
            }
        }
    }
    v
}

impl Bar {
    pub fn new(g: &Gfx, mon: MonitorInfo, cfg: &BarCfg, layout: Layout) -> Option<Bar> {
        let hwnd = gfx::create_layered(w!("TesselBar"), "tessel bar", Some(bar_proc), true, true)?;
        let s = mon.dpi as f32 / 96.0;
        let w = mon.rect.w;
        let t = crate::theme::current();
        let style = BarStyle::of(&t);
        let h = (style.strip() * s).round() as i32;
        PNGS.with(|p| p.borrow_mut().clear());
        let mut b = Bar {
            hwnd,
            rude: false,
            mon,
            s,
            w,
            h,
            surf: Surface::new(g, w, h),
            hits: vec![],
            hover: None,
            last: None,
            appbar: false,
            hidden: false,
            tray_open: false,
            tray_keys: vec![],
            items: build_items(cfg, &layout),
            bottom: style.bottom(),
            exclusive: style.exclusive,
            style,
            theme: None,
        };
        b.refresh_looks(&t);
        b.register_appbar();
        Some(b)
    }

    /// Style and module looks — recomputed if the theme changed.
    fn refresh_looks(&mut self, t: &Arc<Theme>) {
        if self.theme.as_ref().is_some_and(|o| Arc::ptr_eq(o, t)) {
            return;
        }
        self.theme = Some(t.clone());
        self.style = BarStyle::of(t);
        for it in &mut self.items {
            let mut l = modules::base(it.kind).look;
            // shared theme states — above the built-in ones, but below per-module ones from the theme and config
            l.over(&Look { state: self.style.state.clone(), ..Default::default() });
            if let Some(x) = self.style.module.get(it.kind.key()) {
                l.over(x);
            }
            if it.name != it.kind.key()
                && let Some(x) = self.style.module.get(&it.name)
            {
                l.over(x);
            }
            l.over(&it.user_look);
            it.look = l;
        }
    }

    /// Height / edge / reservation changed in the style — rebuild the window.
    fn ensure_geometry(&mut self, g: &Gfx) {
        let h = (self.style.strip() * self.s).round() as i32;
        let (bottom, excl) = (self.style.bottom(), self.style.exclusive);
        if h == self.h && bottom == self.bottom && excl == self.exclusive {
            return;
        }
        self.remove_appbar();
        self.h = h;
        self.bottom = bottom;
        self.exclusive = excl;
        self.surf = Surface::new(g, self.w, h);
        self.register_appbar();
    }

    /// Top of the bar strip on screen.
    fn top(&self) -> i32 {
        if self.bottom { self.mon.rect.y + self.mon.rect.h - self.h } else { self.mon.rect.y }
    }

    fn appbar_data(&self) -> APPBARDATA {
        let top = self.top();
        APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            uCallbackMessage: WM_APPBAR,
            uEdge: if self.bottom { ABE_BOTTOM } else { ABE_TOP },
            rc: RECT { left: self.mon.rect.x, top, right: self.mon.rect.x + self.mon.rect.w, bottom: top + self.h },
            lParam: LPARAM(0),
        }
    }

    fn register_appbar(&mut self) {
        if self.exclusive {
            let mut d = self.appbar_data();
            unsafe {
                self.appbar = SHAppBarMessage(ABM_NEW, &mut d) != 0;
            }
        }
        self.reposition();
    }

    fn remove_appbar(&mut self) {
        if self.appbar {
            let mut d = self.appbar_data();
            unsafe {
                SHAppBarMessage(ABM_REMOVE, &mut d);
            }
            self.appbar = false;
        }
    }

    /// Ask Explorer for a strip at the monitor edge and move there.
    pub fn reposition(&mut self) {
        let mut d = self.appbar_data();
        unsafe {
            if self.appbar {
                SHAppBarMessage(ABM_QUERYPOS, &mut d);
                if self.bottom {
                    d.rc.top = d.rc.bottom - self.h;
                } else {
                    d.rc.bottom = d.rc.top + self.h;
                }
                SHAppBarMessage(ABM_SETPOS, &mut d);
            }
            let r = d.rc;
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                r.left,
                r.top,
                self.w,
                self.h,
                SWP_NOACTIVATE | if self.hidden { SWP_HIDEWINDOW } else { SWP_SHOWWINDOW },
            );
        }
        self.last = None;
    }

    pub fn set_hidden(&mut self, hidden: bool) {
        if hidden == self.hidden {
            return;
        }
        self.hidden = hidden;
        unsafe {
            let _ = ShowWindow(self.hwnd, if hidden { SW_HIDE } else { SW_SHOWNOACTIVATE });
            if !hidden {
                let _ =
                    SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
        self.last = None;
    }

    pub fn destroy(&mut self) {
        self.remove_appbar();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    /// The module under a screen point, for its popup: where it is on screen (the bar's full
    /// height), its type and its `lang`.
    pub fn popup_anchor(&self, sx: i32, sy: i32) -> Option<(RECT, Kind, Option<String>)> {
        let top = self.top();
        let (x, y) = ((sx - self.mon.rect.x) as f32, (sy - top) as f32);
        let (r, i) = self.hits.iter().find_map(|(r, h)| match h {
            Hit::Module(i) | Hit::Cell(i, _) if r.contains(x, y) => Some((*r, *i)),
            _ => None,
        })?;
        let it = self.items.get(i)?;
        let left = self.mon.rect.x + r.x.round() as i32;
        let rect = RECT { left, top, right: left + r.w.round() as i32, bottom: top + self.h };
        Some((rect, it.kind, it.cfg.lang.clone()))
    }

    /// The first module of a type on this bar, for `popup <name>`.
    pub fn module_anchor(&self, kind: Kind) -> Option<(RECT, Option<String>)> {
        let (r, it) = self.hits.iter().find_map(|(r, h)| match h {
            Hit::Module(i) => self.items.get(*i).filter(|it| it.kind == kind).map(|it| (*r, it)),
            _ => None,
        })?;
        let (top, left) = (self.top(), self.mon.rect.x + r.x.round() as i32);
        Some((RECT { left, top, right: left + r.w.round() as i32, bottom: top + self.h }, it.cfg.lang.clone()))
    }

    pub fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        let (x, y) = (x as f32, y as f32);
        self.hits.iter().find(|(r, _)| r.contains(x, y)).map(|(_, h)| *h)
    }

    /// This monitor's number in the core state (1…).
    pub fn core_index(&self, st: &State) -> Option<usize> {
        st.monitors.iter().position(|m| m.device == self.mon.device).map(|i| i + 1)
    }

    /// Action for a click at a point in the window.
    pub fn click(&self, x: i32, y: i32, b: Button) -> Action {
        let Some(hit) = self.hit(x, y) else { return Action::None };
        match hit {
            Hit::Tray(t) => match self.tray_keys.get(t) {
                Some(k) => Action::Tray(
                    *k,
                    if b == Button::Right { super::tray::Button::Right } else { super::tray::Button::Left },
                ),
                None => Action::None,
            },
            Hit::TrayMore => Action::TrayToggle,
            Hit::Module(i) | Hit::Cell(i, _) => {
                let Some(it) = self.items.get(i) else { return Action::None };
                let s = match b {
                    Button::Left => &it.cfg.on_click,
                    Button::Right => &it.cfg.on_right_click,
                    Button::Middle => &it.cfg.on_middle_click,
                };
                self.module_action(it, hit, s.as_deref())
            }
        }
    }

    /// Action for the wheel at a point in the window.
    pub fn wheel(&self, x: i32, y: i32, up: bool) -> Action {
        match self.hit(x, y) {
            Some(hit @ (Hit::Module(i) | Hit::Cell(i, _))) => {
                let Some(it) = self.items.get(i) else { return Action::None };
                let s = if up { &it.cfg.on_scroll_up } else { &it.cfg.on_scroll_down };
                self.module_action(it, hit, s.as_deref())
            }
            _ => Action::None,
        }
    }

    fn module_action(&self, it: &Item, hit: Hit, s: Option<&str>) -> Action {
        let Some(s) = s else { return Action::None };
        let s = match hit {
            Hit::Cell(_, n) => s.replace("{index}", &n.to_string()),
            _ => s.to_string(),
        };
        let a = modules::action(&s, it.cfg.step.unwrap_or(2));
        if it.kind == Kind::Custom {
            // like waybar: the module's script is restarted after an action
            match a {
                Action::Shell(c, _) => return Action::Shell(c, Some(it.name.clone())),
                Action::None => {}
                _ => modules::kick(&it.name),
            }
        }
        a
    }

    fn model(&self, st: &State, sys: &Snapshot, tray: &[TrayView], tray_max: usize, store: &Store) -> Model {
        let me = st.monitors.iter().find(|m| m.device == self.mon.device);
        let cur = me.map(|m| m.ws).unwrap_or(0);
        let logical_w = self.w as f32 / self.s;
        let mut views: Vec<View> = self
            .items
            .iter()
            .map(|it| {
                if it.cfg.min_monitor_width.is_some_and(|m| logical_w < m) {
                    return View { body: Body::Hidden, look: Look::default(), tip: String::new() };
                }
                self.view(it, st, cur, sys, tray, store)
            })
            .collect();
        // a tray icon or a module with a tooltip under the mouse — tooltip at its center
        let tip = match self.hover {
            Some(Hit::Tray(i)) => tray.get(i).map(|t| t.tip.lines().next().unwrap_or("").to_string()),
            Some(Hit::Module(i) | Hit::Cell(i, _)) => {
                views.get(i).map(|v| v.tip.lines().collect::<Vec<_>>().join(" · ")).filter(|t| !t.is_empty())
            }
            _ => None,
        };
        if let Some(tip) = tip {
            for (v, it) in views.iter_mut().zip(&self.items) {
                if it.kind == Kind::Title && it.cfg.min_monitor_width.is_none_or(|m| logical_w >= m) {
                    v.body = Body::Title { text: tip.clone(), hwnd: 0 };
                    if v.look == Look::default() {
                        v.look = it.look.with_classes(&[]);
                    }
                }
            }
        }
        Model {
            w: self.w,
            h: self.h,
            theme: self.theme.as_ref().map(|t| Arc::as_ptr(t) as usize).unwrap_or(0),
            views,
            focused_mon: me.map(|m| m.focused).unwrap_or(false),
            hover: self.hover,
            hidden: self.hidden,
            tray: tray.iter().map(|t| (t.key, t.rev)).collect(),
            tray_open: self.tray_open,
            tray_max,
        }
    }

    /// One module's data for the frame.
    fn view(&self, it: &Item, st: &State, cur: usize, sys: &Snapshot, tray: &[TrayView], store: &Store) -> View {
        let hidden = || View { body: Body::Hidden, look: Look::default(), tip: String::new() };
        let simple = |body: Body, classes: &[String]| {
            let look = it.look.with_classes(classes);
            if look.hidden == Some(true) {
                return hidden();
            }
            View { body, look, tip: it.cfg.tooltip.clone().unwrap_or_default() }
        };
        let mut vals: HashMap<&'static str, String> = HashMap::new();
        let mut classes: Vec<String> = vec![];
        let mut pct: Option<f32> = None;
        let mut inverse = false;
        let (mut data_icon, mut data_color, mut data_tip) = (None, None, String::new());
        match it.kind {
            Kind::Logo => {
                let mode = if st.game {
                    "game"
                } else if st.paused {
                    "pause"
                } else {
                    "normal"
                };
                let v = simple(Body::Hidden, &[mode.to_string()]);
                let icon = v.look.icon.as_deref().and_then(modules::icon);
                return View { body: Body::Logo { icon }, ..v };
            }
            Kind::Workspaces => {
                let show_empty = it.cfg.show_empty.unwrap_or(true);
                let mut cells = vec![];
                for n in 1..=9usize {
                    let here = n == cur;
                    let elsewhere = !here && st.monitors.iter().any(|m| m.ws == n);
                    let wins = st.workspaces.get(n - 1).map(|w| w.windows.len()).unwrap_or(0);
                    let busy = wins > 0;
                    if !show_empty && !busy && !here && !elsewhere {
                        continue;
                    }
                    let mut cl = vec![if busy { "occupied" } else { "empty" }.to_string()];
                    if elsewhere {
                        cl.push("visible".into());
                    }
                    if here {
                        cl.push("focused".into());
                    }
                    let look = it.look.with_classes(&cl);
                    if look.hidden == Some(true) {
                        continue;
                    }
                    let key = n.to_string();
                    let name = it.cfg.names.as_ref().and_then(|m| m.get(&key)).cloned().unwrap_or_else(|| key.clone());
                    let get = |k: &str| match k {
                        "index" => Some(n.to_string()),
                        "roman" => Some(super::ornament::roman(n)),
                        "name" => Some(name.clone()),
                        "windows" => Some(wins.to_string()),
                        _ => None,
                    };
                    let text = modules::fmt(look.format.as_deref().unwrap_or("{index}"), &get);
                    let icon = it
                        .cfg
                        .icons
                        .as_ref()
                        .and_then(|m| m.get(&key))
                        .or(look.icon.as_ref())
                        .and_then(|s| modules::icon(s));
                    let text = if text.is_empty() && icon.is_none() { n.to_string() } else { text };
                    cells.push(Cell { n, text, icon, busy, look });
                }
                if cells.is_empty() {
                    return hidden();
                }
                return simple(Body::Workspaces(cells), &[]);
            }
            Kind::Scratchpad => {
                let (n, shown) = (st.scratch.len(), st.scratch_shown);
                if n == 0 {
                    return hidden();
                }
                let v = simple(Body::Hidden, &if shown { vec!["shown".to_string()] } else { vec![] });
                let text =
                    modules::fmt(v.look.format.as_deref().unwrap_or(""), &|k| (k == "count").then(|| n.to_string()));
                return View { body: Body::Scratch(text), ..v };
            }
            Kind::Title => {
                let focus = st.workspaces.get(cur.wrapping_sub(1)).and_then(|w| w.focus).filter(|h| win::exists(*h));
                let v = simple(Body::Hidden, &[]);
                let f = v.look.format.clone().unwrap_or_else(|| "{title}".into());
                let title = focus.map(win::title).unwrap_or_default();
                let app = if f.contains("{app") {
                    focus.map(|h| win::exe_of_pid(win::pid(h))).unwrap_or_default().trim_end_matches(".exe").to_string()
                } else {
                    String::new()
                };
                let text = if title.is_empty() {
                    String::new()
                } else {
                    modules::fmt(&f, &|k| match k {
                        "title" => Some(title.clone()),
                        "app" => Some(app.clone()),
                        _ => None,
                    })
                };
                return View { body: Body::Title { text, hwnd: focus.unwrap_or(0) }, ..v };
            }
            Kind::Tray => {
                return if tray.is_empty() { hidden() } else { simple(Body::Tray, &[]) };
            }
            Kind::Barcode => return simple(Body::Barcode, &[]),
            Kind::Spacer => return simple(Body::Spacer, &[]),
            Kind::Separator => return simple(Body::Separator, &[]),
            Kind::Clock => {
                let v = simple(Body::Hidden, &[]);
                let tm = modules::Tm::now();
                let en = it.cfg.lang.as_deref().is_some_and(|l| l.eq_ignore_ascii_case("en"));
                let time = modules::strftime(v.look.format.as_deref().unwrap_or("%H:%M"), &tm, en);
                let date = modules::strftime(it.cfg.format_date.as_deref().unwrap_or(""), &tm, en);
                let tip = it.cfg.tooltip.as_deref().map(|t| modules::strftime(t, &tm, en)).unwrap_or_default();
                return View { body: Body::Clock { time, date }, tip, ..v };
            }
            Kind::Cpu => {
                vals.insert("usage", sys.cpu.to_string());
                pct = Some(sys.cpu as f32);
            }
            Kind::Mem => {
                vals.insert("percentage", sys.mem.to_string());
                vals.insert("used", modules::bytes(sys.mem_total.saturating_sub(sys.mem_avail)));
                vals.insert("total", modules::bytes(sys.mem_total));
                vals.insert("avail", modules::bytes(sys.mem_avail));
                pct = Some(sys.mem as f32);
            }
            Kind::Net => {
                vals.insert("down", sysinfo::rate(sys.down));
                vals.insert("up", sysinfo::rate(sys.up));
                classes.push(
                    match sys.net {
                        Net::Wifi => "wifi",
                        Net::Wired => "wired",
                        Net::None => "disconnected",
                    }
                    .into(),
                );
            }
            Kind::Volume => match sys.volume {
                Some(v) => {
                    vals.insert("volume", v.to_string());
                    pct = Some(v as f32);
                    if v == 0 {
                        classes.push("silent".into());
                    }
                    if sys.muted {
                        classes.push("muted".into());
                    }
                }
                None => {
                    vals.insert("volume", "—".into());
                    classes.push("unavailable".into());
                }
            },
            Kind::Kbd => {
                vals.insert("lang", sys.lang.clone());
            }
            Kind::Battery => {
                let Some((p, charging)) = sys.battery else { return hidden() };
                vals.insert("capacity", p.to_string());
                pct = Some(p as f32);
                inverse = true;
                classes.push(if charging { "charging" } else { "discharging" }.into());
            }
            Kind::Disk => {
                let path = it.cfg.path.clone().unwrap_or_else(|| "C:\\".into());
                let Some(d) = store.disk.get(&path) else { return hidden() };
                let used = d.total.saturating_sub(d.free);
                let used_pct = (used as f64 * 100.0 / d.total.max(1) as f64).round() as u32;
                vals.insert("free", modules::bytes(d.free));
                vals.insert("total", modules::bytes(d.total));
                vals.insert("used", modules::bytes(used));
                vals.insert("used_pct", used_pct.to_string());
                vals.insert("free_pct", (100 - used_pct.min(100)).to_string());
                vals.insert("path", path);
                pct = Some(used_pct as f32);
            }
            Kind::Gpu => {
                let Some(g) = store.gpu.get(&it.cfg.device.unwrap_or(0)) else { return hidden() };
                vals.insert("util", g.util.to_string());
                vals.insert("mem_util", g.mem_util.to_string());
                vals.insert("temp", g.temp.to_string());
                vals.insert("mem_used", modules::bytes(g.mem_used));
                vals.insert("mem_total", modules::bytes(g.mem_total));
                vals.insert("mem_pct", (g.mem_used as f64 * 100.0 / g.mem_total.max(1) as f64).round().to_string());
                vals.insert("name", g.name.clone());
                vals.insert("power", g.power.to_string());
                vals.insert("clock", g.clock.to_string());
                vals.insert("fan", g.fan.map(|f| f.to_string()).unwrap_or_default());
                pct = Some(g.util as f32);
            }
            Kind::Media => {
                let Some(m) = &store.media else { return hidden() };
                if !m.playing && it.cfg.hide_paused == Some(true) {
                    return hidden();
                }
                let song =
                    if m.artist.trim().is_empty() { m.title.clone() } else { format!("{} — {}", m.artist, m.title) };
                vals.insert("title", m.title.clone());
                vals.insert("artist", m.artist.clone());
                vals.insert("album", m.album.clone());
                vals.insert("app", m.app.clone());
                vals.insert("song", song);
                vals.insert("status", if m.playing { "playing" } else { "paused" }.into());
                classes.push(if m.playing { "playing" } else { "paused" }.into());
            }
            Kind::Notify => {
                let n = &store.notes;
                let (count, new) = modules::notify::summary(n);
                vals.insert("count", count.to_string());
                vals.insert("new", new.to_string());
                classes.push(
                    if n.allowed == Some(false) {
                        "denied"
                    } else if count == 0 {
                        "empty"
                    } else if new > 0 {
                        "new"
                    } else {
                        "read"
                    }
                    .into(),
                );
            }
            Kind::Text => {}
            Kind::Custom => {
                let Some(o) = store.custom.get(&it.name) else { return hidden() };
                vals.insert("text", o.text.clone());
                vals.insert("alt", o.alt.clone());
                vals.insert("tooltip", o.tooltip.clone());
                vals.insert("percentage", o.percentage.map(|p| format!("{}", p.round())).unwrap_or_default());
                pct = o.percentage;
                classes.extend(o.classes.iter().cloned());
                data_icon = o.icon.clone();
                data_color = o.color.clone();
                data_tip = o.tooltip.clone();
            }
        }
        // ---- text module ----
        if let (Some(states), Some(p)) = (&it.cfg.states, pct)
            && let Some(c) = modules::state_for(states, p, inverse)
        {
            classes.insert(0, c);
        }
        let mut look = it.look.with_classes(&classes);
        if look.hidden == Some(true) {
            return hidden();
        }
        if let Some(c) = data_color {
            look.color = Some(ColorRef(c));
        }
        let get = |k: &str| vals.get(k).cloned();
        let value = modules::fmt(look.format.as_deref().unwrap_or(""), &get);
        let label = look.label.as_deref().map(|l| modules::fmt(l, &get)).unwrap_or_default();
        let state_icon = classes.iter().rev().find_map(|c| it.look.state.get(c).and_then(|l| l.icon.clone()));
        let level = match (&it.cfg.format_icons, pct) {
            (Some(icons), Some(p)) => modules::level_icon(icons, p.clamp(0.0, 100.0).round() as u32),
            _ => None,
        };
        // `icon = "none"` in the module's look turns off every icon (levels, states, scripts) — a state can set one back
        let no_icons = look.icon.as_deref().is_some_and(|s| s.trim().eq_ignore_ascii_case("none"));
        let icon = if no_icons { state_icon } else { state_icon.or(data_icon).or(level).or(look.icon.clone()) };
        let icon = icon.as_deref().and_then(modules::icon);
        let meter = if it.cfg.meter == Some(true) { pct.map(|p| p / 100.0) } else { None };
        if value.is_empty() && label.is_empty() && icon.is_none() && meter.is_none() {
            return hidden();
        }
        let tip = it.cfg.tooltip.as_deref().map(|t| modules::fmt(t, &get)).unwrap_or(data_tip);
        View { body: Body::Text { label, icon, value, meter }, look, tip }
    }

    /// Repaint if anything changed (or `force`).
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        g: &Gfx,
        icons: &mut Icons,
        st: &State,
        sys: &Snapshot,
        tray: &[TrayView],
        tray_max: usize,
        force: bool,
    ) {
        if self.hidden {
            return;
        }
        let t = crate::theme::current();
        self.refresh_looks(&t);
        self.ensure_geometry(g);
        let store = modules::store();
        let m = self.model(st, sys, tray, tray_max, &store);
        if !force && self.last.as_ref() == Some(&m) {
            return;
        }
        let Some(surf) = self.surf.take() else { return };
        let title = m
            .views
            .iter()
            .zip(&self.items)
            .find_map(|(v, it)| match &v.body {
                Body::Title { hwnd, .. } if *hwnd != 0 && it.look.icon_size.unwrap_or(16.0) > 0.0 => {
                    Some((*hwnd, (it.look.icon_size.unwrap_or(16.0) * self.s).round().max(1.0) as i32))
                }
                _ => None,
            });
        let mut icon = title.and_then(|(h, size)| icons.for_window(g, h, size));
        if let Some(Hit::Tray(i)) = self.hover
            && let Some(t) = tray.get(i)
        {
            icon = t.bmp.clone();
        }
        self.tray_keys = tray.iter().map(|t| t.key).collect();
        let mut hits = vec![];
        let f = Frame {
            m: &m,
            items: &self.items,
            t: &t,
            st: &self.style,
            s: self.s,
            w: self.w as f32,
            icon: icon.as_ref(),
            tray,
        };
        surf.present(g, self.hwnd, self.mon.rect.x, self.top(), |c| {
            draw(c, &f, &mut hits);
        });
        self.surf = Some(surf);
        if !tray.is_empty() {
            let (ox, oy) = (self.mon.rect.x, self.top());
            let screen = |r: &RectF| RECT {
                left: ox + r.x.round() as i32,
                top: oy + r.y.round() as i32,
                right: ox + (r.x + r.w).round() as i32,
                bottom: oy + (r.y + r.h).round() as i32,
            };
            let icons = hits.iter().filter_map(|(r, h)| match h {
                Hit::Tray(i) => tray.get(*i).map(|t| (t.key, screen(r))),
                _ => None,
            });
            let more = hits.iter().find(|(_, h)| matches!(h, Hit::TrayMore)).map(|(r, _)| screen(r));
            super::tray::set_rects(icons.collect(), more);
        }
        self.hits = hits;
        self.last = Some(m);
    }
}

// ---------- drawing ----------

/// Everything needed to draw a frame.
struct Frame<'a> {
    m: &'a Model,
    items: &'a [Item],
    t: &'a Theme,
    st: &'a BarStyle,
    s: f32,
    w: f32,
    icon: Option<&'a IWICBitmapSource>,
    tray: &'a [TrayView],
}

impl Frame<'_> {
    fn px(&self, v: f32) -> f32 {
        v * self.s
    }

    fn col(&self, c: &Option<ColorRef>, def: &str) -> Color {
        match c {
            Some(c) => self.t.resolve(c).into(),
            None => self.t.resolve(&ColorRef::new(def)).into(),
        }
    }

    fn stops(&self, f: &Fill) -> Vec<(f32, Color)> {
        self.t.fill(f).into_iter().map(|(p, c)| (p, c.into())).collect()
    }

    /// Text fill: `fill` (gradient) or `color`.
    fn ink(&self, l: &Look) -> Vec<(f32, Color)> {
        match &l.fill {
            Some(f) => self.stops(f),
            None => vec![(0.0, self.col(&l.color, "ink"))],
        }
    }

    fn font(&self, spec: &Option<FontSpec>, base: &str) -> Font {
        let f = self.t.font_or(spec.as_ref().unwrap_or(&FontSpec::default()), base);
        Font { family: intern(&f.family), size: f.size * self.s, weight: f.weight as i32, italic: f.italic }
    }

    fn hover_col(&self, l: &Look) -> Color {
        match &l.hover {
            Some(c) => self.t.resolve(c).into(),
            None => self.t.resolve(&self.st.hover).into(),
        }
    }
}

fn paint(v: &[(f32, Color)], vertical: bool) -> Paint<'_> {
    match v {
        [] => Paint::Solid(Color(0.0, 0.0, 0.0, 0.0)),
        [(_, c)] => Paint::Solid(*c),
        _ if vertical => Paint::VGrad(v),
        _ => Paint::HGrad(v),
    }
}

fn intern(s: &str) -> &'static str {
    thread_local! {
        static NAMES: RefCell<HashSet<&'static str>> = RefCell::new(HashSet::new());
    }
    NAMES.with(|n| {
        let mut n = n.borrow_mut();
        if let Some(x) = n.get(s) {
            return *x;
        }
        let l: &'static str = Box::leak(s.to_string().into_boxed_str());
        n.insert(l);
        l
    })
}

thread_local! {
    static PNGS: RefCell<HashMap<String, Option<IWICBitmapSource>>> = RefCell::new(HashMap::new());
}

/// PNG icon from disk (cached until the bars are rebuilt).
fn png(g: &Gfx, path: &str) -> Option<IWICBitmapSource> {
    if let Some(v) = PNGS.with(|p| p.borrow().get(path).cloned()) {
        return v;
    }
    let v = unsafe {
        let p = crate::win::wide(path);
        (|| -> windows::core::Result<IWICBitmapSource> {
            let dec = g.wic.CreateDecoderFromFilename(
                PCWSTR(p.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )?;
            let frame = dec.GetFrame(0)?;
            let conv = g.wic.CreateFormatConverter()?;
            conv.Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            g.wic.CreateBitmapFromSource(&conv, WICBitmapCacheOnLoad)?.cast()
        })()
        .map_err(|e| crate::log::warn(format!("bar: icon \"{path}\" failed to load: {e}")))
        .ok()
    };
    PNGS.with(|p| p.borrow_mut().insert(path.to_string(), v.clone()));
    v
}

fn brackets(c: &mut gfx::Canvas, r: RectF, len: f32, col: Color, s: f32) {
    let t = 1.0 * s;
    let (x0, y0, x1, y1) = (r.x, r.y, r.right(), r.bottom());
    c.line(x0, y0, x0 + len, y0, t, col);
    c.line(x0, y0, x0, y0 + len, t, col);
    c.line(x1, y1, x1 - len, y1, t, col);
    c.line(x1, y1, x1, y1 - len, t, col);
    c.line(x1, y0, x1 - len * 0.6, y0, t, col.alpha(0.5));
    c.line(x0, y1, x0 + len * 0.6, y1, t, col.alpha(0.5));
}

/// Glow behind block `r`: an ellipse `size` times wider and slightly taller than the block.
fn glow(c: &mut gfx::Canvas, r: RectF, col: Color, size: f32) {
    let (w, h) = (r.w * size.max(0.1) * 1.25, r.h * size.max(0.1) * 1.1);
    c.glow(RectF::new(r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, w, h), col);
}

fn meter(c: &mut gfx::Canvas, r: RectF, frac: f32, stops: &[(f32, Color)], track: Color) {
    c.fill_round(r, r.h / 2.0, Paint::Solid(track));
    let f = RectF::new(r.x, r.y, (r.w * frac.clamp(0.0, 1.0)).max(r.h), r.h);
    c.fill_round(f, r.h / 2.0, paint(stops, false));
}

/// Icon: an icon-font glyph or a PNG, centered in the rectangle.
fn draw_icon(c: &mut gfx::Canvas, icon: &Icon, r: RectF, font: &Font, col: Color) {
    match icon {
        Icon::Glyph(gl) => c.text(gl, font, r, Paint::Solid(col), Align::Center),
        Icon::Png(p) => {
            if let Some(b) = png(c.g, p) {
                let sz = r.w.min(r.h);
                c.image(&b, RectF::new(r.x + (r.w - sz) / 2.0, r.y + (r.h - sz) / 2.0, sz, sz), 1.0);
            }
        }
    }
}

/// Module padding (px at 100%).
fn pad(l: &Look) -> (f32, f32) {
    l.padding.map(|p| p.lr()).unwrap_or((0.0, 0.0))
}

/// Module width in px (title — without the `max_width` limit, `draw` shrinks it).
fn width(c: &gfx::Canvas, f: &Frame, i: usize) -> f32 {
    let v = &f.m.views[i];
    let l = &v.look;
    let (pl, pr) = pad(l);
    let minw = f.px(l.min_width.unwrap_or(0.0));
    let w = match &v.body {
        Body::Hidden => 0.0,
        Body::Logo { .. } => f.px(l.icon_size.unwrap_or(7.0)) * 2.0 + f.px(pl + pr),
        Body::Workspaces(cells) => {
            let gap = f.px(l.spacing.unwrap_or(2.0));
            let n = cells.len() as f32;
            cells.iter().map(|cl| cell_width(c, f, cl)).sum::<f32>() + gap * (n - 1.0).max(0.0)
        }
        Body::Scratch(t) => (c.g.measure(t, &f.font(&l.font, "mono")).0 + f.px(pl + pr)).max(minw),
        Body::Title { text, .. } => {
            let isz = f.px(l.icon_size.unwrap_or(16.0));
            let tw = c.g.measure(text, &f.font(&l.font, "sans")).0;
            if isz > 0.0 { tw + isz + f.px(pl + 7.0 + pr) } else { tw + f.px(pl + pr) }
        }
        Body::Tray => {
            let (n, overflow) = tray_count(f);
            let step = f.px(l.icon_size.unwrap_or(16.0)) + f.px(l.spacing.unwrap_or(9.0));
            n as f32 * step + if overflow { f.px(18.0) + f.px(2.0) } else { 0.0 }
        }
        Body::Barcode => BARCODE.iter().map(|b| f.px(*b) + f.px(1.5)).sum(),
        Body::Clock { time, date } => {
            let tw = c.g.measure(time, &f.font(&l.font, "display")).0;
            let dw = if date.is_empty() { 0.0 } else { c.g.measure(date, &f.font(&l.label_font, "mono")).0 };
            tw.max(dw) + f.px(pl + pr)
        }
        Body::Text { label, icon, value, meter } => {
            let lw =
                if label.is_empty() { 0.0 } else { c.g.measure(label, &f.font(&l.label_font, "mono")).0 + f.px(5.0) };
            let gw = if icon.is_some() { f.px(l.icon_size.unwrap_or(14.0) + 2.0) } else { 0.0 };
            let mw = if meter.is_some() { f.px(l.meter_width.unwrap_or(26.0) + 6.0) } else { 0.0 };
            let vw = c.g.measure(value, &f.font(&l.font, "mono")).0;
            lw + gw + mw + vw + f.px(pl + pr)
        }
        Body::Spacer => 0.0,
        Body::Separator => f.px(1.0),
    };
    let w = w.max(minw);
    match l.max_width {
        Some(m) if m > 1.0 && !matches!(v.body, Body::Title { .. }) => w.min(f.px(m)),
        _ => w,
    }
}

fn cell_width(c: &gfx::Canvas, f: &Frame, cl: &Cell) -> f32 {
    let l = &cl.look;
    let (pl, pr) = pad(l);
    let tw = if cl.text.is_empty() { 0.0 } else { c.g.measure(&cl.text, &f.font(&l.font, "mono")).0 };
    let iw = if cl.icon.is_some() {
        f.px(l.icon_size.unwrap_or(14.0)) + if tw > 0.0 { f.px(2.0) } else { 0.0 }
    } else {
        0.0
    };
    (iw + tw + f.px(pl + pr)).max(f.px(l.min_width.unwrap_or(23.0)))
}

const BARCODE: [f32; 14] = [1.0, 2.0, 1.0, 1.0, 3.0, 1.0, 2.0, 1.0, 1.0, 2.0, 1.0, 3.0, 1.0, 1.0];

/// (how many tray icons are visible, whether there is a "⌃")
fn tray_count(f: &Frame) -> (usize, bool) {
    let overflow = f.tray.len() > f.m.tray_max.max(1);
    let n = if overflow && !f.m.tray_open { f.m.tray_max.max(1) } else { f.tray.len() };
    (n, overflow)
}

fn draw(c: &mut gfx::Canvas, f: &Frame, hits: &mut Vec<(RectF, Hit)>) {
    let st = f.st;
    let (s, w) = (f.s, f.w);
    let px = |v: f32| v * s;
    let (mt, mr, _, ml) = st.margin.trbl();
    let panel = RectF::new(px(ml), px(mt), w - px(ml + mr), px(st.height));
    let cut = if st.radius > 0.0 { 0.0 } else { px(st.cut.max(0.0)) };
    let (x0, y0, x1, y1) = (panel.x, panel.y, panel.right(), panel.bottom());
    let bg = f.stops(&st.background);
    let border = (st.border_width > 0.0).then(|| (px(st.border_width), Color::from(f.t.resolve(&st.border))));
    if st.radius > 0.0 {
        let r = px(st.radius);
        c.fill_round(panel, r, paint(&bg, true));
        if let Some((bw, bc)) = border {
            c.stroke_round(panel, r, bw, Paint::Solid(bc));
        }
    } else {
        let shape = [(x0 + cut, y0), (x1, y0), (x1, y1 - cut), (x1 - cut, y1), (x0, y1), (x0, y0 + cut)];
        c.polygon(&shape, Some(paint(&bg, true)), border);
    }
    if let Some(wv) = &st.wave {
        c.push_clip(panel.inset(px(1.0), px(1.0)));
        super::ornament::wave(c, &wv.resolve(f.t), panel, s);
        c.pop_clip();
    }
    if let Some(fr) = &st.frame {
        super::ornament::frame(c, &fr.resolve(f.t), panel, s);
    }
    // trail along the edge (brighter on the active monitor)
    let edge = st.accent_edge.trim().to_ascii_lowercase();
    if edge != "none" && st.accent_height > 0.0 {
        let a = if f.m.focused_mon { st.accent_alpha } else { st.accent_alpha_unfocused };
        let stops: Vec<(f32, Color)> = f.stops(&st.accent).into_iter().map(|(p, c)| (p, c.alpha(a))).collect();
        let start = st.accent_start.clamp(0.0, 1.0);
        let ty = if edge == "top" { y0 } else { y1 - px(st.accent_height) };
        let trail = RectF::new(x0 + panel.w * start, ty, panel.w * (1.0 - start) - cut, px(st.accent_height));
        c.fill(trail, paint(&stops, false));
    }
    let cy = panel.y + panel.h / 2.0;
    let (pad_l, pad_r) = st.padding.lr();
    let visible = |i: usize| !matches!(f.m.views[i].body, Body::Hidden);
    let margin = |i: usize| {
        let (a, b) = f.m.views[i].look.margin.map(|m| m.lr()).unwrap_or((0.0, 0.0));
        (px(a), px(b))
    };
    let block = |i: usize, x: f32, wd: f32| {
        let inset = px(f.m.views[i].look.inset.unwrap_or(0.0));
        RectF::new(x, panel.y + inset, wd, (panel.h - 2.0 * inset).max(0.0))
    };
    let idx =
        |sec: Sec| -> Vec<usize> { (0..f.items.len()).filter(|&i| f.items[i].sec == sec && visible(i)).collect() };

    // ---- left to right ----
    let mut x = x0 + px(pad_l);
    for i in idx(Sec::Left) {
        let (a, b) = margin(i);
        x += a;
        let wd = width(c, f, i);
        draw_module(c, f, i, block(i, x, wd), cy, hits);
        x += wd + b;
    }
    let left_end = x + px(st.section_gap);

    // ---- right to left; modules with priority hide when space runs out ----
    let mut rx = x1 - px(pad_r);
    let right = idx(Sec::Right);
    let mut keep: Option<HashSet<usize>> = None;
    for &i in right.iter().rev() {
        let prio = f.m.views[i].look.priority;
        if prio.is_some() && keep.is_none() {
            let reserve = px(if w / s >= st.wide { st.title_space } else { st.title_space_narrow });
            let budget = rx - left_end - reserve;
            let mut order: Vec<usize> =
                right.iter().rev().copied().filter(|&j| f.m.views[j].look.priority.is_some()).collect();
            order.sort_by_key(|&j| f.m.views[j].look.priority);
            let mut used = 0.0;
            let mut k = HashSet::new();
            for j in order {
                let (a, b) = margin(j);
                let need = width(c, f, j) + a + b;
                if used + need <= budget {
                    used += need;
                    k.insert(j);
                }
            }
            keep = Some(k);
        }
        if prio.is_some() && !keep.as_ref().is_some_and(|k| k.contains(&i)) {
            continue;
        }
        let (a, b) = margin(i);
        rx -= b;
        let wd = width(c, f, i);
        let r = block(i, rx - wd, wd);
        draw_module(c, f, i, r, cy, hits);
        rx = r.x - a;
    }
    let right_start = rx;

    // ---- centered (the title shrinks so it doesn't overlap the side groups) ----
    let gap = px(st.center_gap);
    let avail = (right_start - left_end - 2.0 * gap).max(0.0);
    let mut center: Vec<(usize, f32)> = idx(Sec::Center).into_iter().map(|i| (i, width(c, f, i))).collect();
    let inner = |v: &[(usize, f32)]| -> f32 {
        v.iter()
            .enumerate()
            .map(|(k, (i, _))| {
                let (a, b) = margin(*i);
                (if k > 0 { a } else { 0.0 }) + (if k + 1 < v.len() { b } else { 0.0 })
            })
            .sum()
    };
    loop {
        let others: f32 = center.iter().filter(|(i, _)| f.items[*i].kind != Kind::Title).map(|(_, wd)| wd).sum::<f32>()
            + inner(&center);
        let mut ok = true;
        for (i, wd) in center.iter_mut() {
            if f.items[*i].kind == Kind::Title {
                let mx = match f.m.views[*i].look.max_width {
                    Some(m) if m <= 1.0 => panel.w * m,
                    Some(m) => px(m),
                    None => f32::MAX,
                };
                *wd = wd.min((avail - others).max(0.0)).min(mx);
                if *wd <= px(st.title_min) {
                    *wd = -1.0;
                    ok = false;
                }
            }
        }
        center.retain(|(_, wd)| *wd >= 0.0);
        let total: f32 = center.iter().map(|(_, wd)| wd).sum::<f32>() + inner(&center);
        if total > avail && !center.is_empty() {
            center.pop();
            continue;
        }
        if ok || center.is_empty() {
            break;
        }
    }
    if !center.is_empty() {
        let total: f32 = center.iter().map(|(_, wd)| wd).sum::<f32>() + inner(&center);
        let mut cx = (w / 2.0 - total / 2.0).max(left_end + gap);
        if cx + total > right_start - gap {
            cx = right_start - gap - total;
        }
        let n = center.len();
        for (k, (i, wd)) in center.into_iter().enumerate() {
            let (a, b) = margin(i);
            if k > 0 {
                cx += a;
            }
            draw_module(c, f, i, block(i, cx, wd), cy, hits);
            cx += wd + if k + 1 < n { b } else { 0.0 };
        }
    }
}

fn draw_module(c: &mut gfx::Canvas, f: &Frame, i: usize, r: RectF, cy: f32, hits: &mut Vec<(RectF, Hit)>) {
    let v = &f.m.views[i];
    let l = &v.look;
    let s = f.s;
    let px = |x: f32| x * s;
    // decorations (barcode, separator, spacer) with no actions and no tooltip ignore the mouse
    let decor = matches!(v.body, Body::Barcode | Body::Spacer | Body::Separator) && !interactive(&f.items[i].cfg);
    let hovered = f.m.hover == Some(Hit::Module(i)) && !decor;
    let plain_hover = !matches!(v.body, Body::Title { .. } | Body::Workspaces(_) | Body::Tray | Body::Spacer);
    if let Some(gc) = &l.glow
        && !matches!(v.body, Body::Workspaces(_))
    {
        glow(c, r, f.t.resolve(gc).into(), l.glow_size.unwrap_or(1.0));
    }
    if hovered && plain_hover {
        c.fill(r, Paint::Solid(f.hover_col(l)));
    }
    if let Some(bg) = &l.bg
        && plain_hover
    {
        let st = f.stops(bg);
        c.fill(r, paint(&st, true));
    }
    if let Some(b) = &l.brackets
        && !matches!(v.body, Body::Workspaces(_))
    {
        brackets(c, r, px(l.brackets_size.unwrap_or(4.0)), f.t.resolve(b).into(), s);
    }
    let pl = px(pad(l).0);
    let off = px(l.offset_y.unwrap_or(0.0));
    match &v.body {
        Body::Hidden | Body::Spacer => {}
        Body::Logo { icon } => {
            let d = px(l.icon_size.unwrap_or(7.0));
            let x = r.x + pl;
            let mid = f.col(&l.color, "accent");
            let low = f.col(&l.color2, "accent2");
            match icon {
                Some(ic) => {
                    let font = f.font(&l.icon_font, "icons");
                    draw_icon(c, ic, RectF::new(x, cy - d, 2.0 * d, 2.0 * d), &font, mid);
                }
                None => {
                    let fill = match &l.fill {
                        Some(fl) => f.stops(fl),
                        None => vec![(0.0, f.col(&None, "white")), (0.5, mid), (1.0, low)],
                    };
                    let stroke = l.border.as_ref().map(|b| f.t.resolve(b).into()).unwrap_or(mid.alpha(0.8));
                    c.polygon(
                        &[(x + d, cy - d), (x + 2.0 * d, cy), (x + d, cy + d), (x, cy)],
                        Some(paint(&fill, true)),
                        Some((px(1.0), stroke)),
                    );
                    c.polygon(
                        &[(x + d, cy - d * 0.45), (x + d * 1.45, cy), (x + d, cy + d * 0.45), (x + d * 0.55, cy)],
                        Some(Paint::Solid(f.col(&l.inner, "bg@0.85"))),
                        None,
                    );
                }
            }
        }
        Body::Workspaces(cells) => {
            let gap = px(l.spacing.unwrap_or(2.0));
            let mut x = r.x;
            for cl in cells {
                let cw = cell_width(c, f, cl);
                let cr = RectF::new(x, r.y, cw, r.h);
                let k = &cl.look;
                if let Some(gc) = &k.glow {
                    glow(c, cr, f.t.resolve(gc).into(), k.glow_size.unwrap_or(1.0));
                }
                if f.m.hover == Some(Hit::Cell(i, cl.n)) {
                    c.fill(cr, Paint::Solid(f.hover_col(k)));
                }
                if let Some(bg) = &k.bg {
                    let st = f.stops(bg);
                    c.fill(cr, paint(&st, true));
                }
                if let Some(b) = &k.brackets {
                    brackets(c, cr, px(k.brackets_size.unwrap_or(4.0)), f.t.resolve(b).into(), s);
                }
                let col = f.col(&k.color, "ink");
                let ink = f.ink(k);
                let font = f.font(&k.font, "mono");
                let koff = px(k.offset_y.unwrap_or(0.0));
                match &cl.icon {
                    None => c.text(
                        &cl.text,
                        &font,
                        RectF::new(cr.x, cr.y + koff, cr.w, cr.h),
                        paint(&ink, true),
                        Align::Center,
                    ),
                    Some(ic) => {
                        let isz = px(k.icon_size.unwrap_or(14.0));
                        let tw = if cl.text.is_empty() { 0.0 } else { c.g.measure(&cl.text, &font).0 };
                        let content = isz + if tw > 0.0 { px(2.0) + tw } else { 0.0 };
                        let mut ix = cr.x + (cr.w - content) / 2.0;
                        let ifont = f.font(&k.icon_font, "icons");
                        let icol = k.icon_color.as_ref().map(|c| f.t.resolve(c).into()).unwrap_or(col);
                        draw_icon(c, ic, RectF::new(ix, cr.y + koff, isz, cr.h), &ifont, icol);
                        ix += isz + px(2.0);
                        if tw > 0.0 {
                            c.text(
                                &cl.text,
                                &font,
                                RectF::new(ix, cr.y + koff, tw + px(2.0), cr.h),
                                paint(&ink, true),
                                Align::Left,
                            );
                        }
                    }
                }
                if let Some(u) = &k.underline {
                    let uw = (cr.w * 0.55).max(px(8.0));
                    let ur = RectF::new(cr.x + (cr.w - uw) / 2.0, cr.bottom() - px(3.0), uw, px(1.5));
                    c.fill_round(ur, px(0.75), Paint::Solid(f.t.resolve(u).into()));
                } else if cl.busy {
                    let dc = k.dot.as_ref().map(|d| f.t.resolve(d).into()).unwrap_or(col);
                    c.ellipse(cr.x + cr.w / 2.0, cr.bottom() - px(2.5), px(1.4), dc.alpha(k.dot_alpha.unwrap_or(0.8)));
                }
                hits.push((cr, Hit::Cell(i, cl.n)));
                x += cw + gap;
            }
            return;
        }
        Body::Scratch(t) => {
            let ink = f.ink(l);
            c.text(t, &f.font(&l.font, "mono"), RectF::new(r.x, r.y + off, r.w, r.h), paint(&ink, true), Align::Center);
        }
        Body::Title { text, .. } => {
            let bg = if hovered { l.hover.as_ref().map(|h| Fill::Solid(h.clone())) } else { None }.or(l.bg.clone());
            if let Some(bg) = bg {
                let st = f.stops(&bg);
                c.fill(r, paint(&st, true));
            } else if hovered {
                c.fill(r, Paint::Solid(f.hover_col(l)));
            }
            if let Some(b) = &l.border {
                let bc: Color = f.t.resolve(b).into();
                c.line(r.x, r.y, r.x, r.bottom(), px(1.0), bc);
                c.line(r.right(), r.y, r.right(), r.bottom(), px(1.0), bc);
            }
            let mut ix = r.x + pl;
            let isz = px(l.icon_size.unwrap_or(16.0));
            if isz > 0.0 {
                if let Some(ic) = f.icon {
                    c.image(ic, RectF::new(ix, cy - isz / 2.0, isz, isz), 1.0);
                }
                ix += isz + px(7.0);
            }
            let ink = f.ink(l);
            c.text(
                text,
                &f.font(&l.font, "sans"),
                RectF::new(ix, r.y + off, r.right() - ix - pl, r.h),
                paint(&ink, true),
                Align::Left,
            );
        }
        Body::Tray => {
            let (n, overflow) = tray_count(f);
            let isz = px(l.icon_size.unwrap_or(16.0));
            let step = isz + px(l.spacing.unwrap_or(9.0));
            let hc = f.hover_col(l);
            for (k, t) in f.tray.iter().enumerate().take(n) {
                let ir = RectF::new(r.x + k as f32 * step, r.y, step, r.h);
                if f.m.hover == Some(Hit::Tray(k)) {
                    c.fill(ir, Paint::Solid(hc));
                }
                if let Some(b) = &t.bmp {
                    c.image(b, RectF::new(ir.x + (step - isz) / 2.0, cy - isz / 2.0, isz, isz), 1.0);
                }
                hits.push((ir, Hit::Tray(k)));
            }
            if overflow {
                let mr = RectF::new(r.right() - px(18.0), r.y, px(18.0), r.h);
                if f.m.hover == Some(Hit::TrayMore) {
                    c.fill(mr, Paint::Solid(hc));
                }
                let glyph = if f.m.tray_open { "\u{E76C}" } else { "\u{E76B}" };
                c.text(
                    glyph,
                    &f.font(&l.icon_font, "icons"),
                    mr,
                    Paint::Solid(f.col(&l.icon_color, "ink_dim")),
                    Align::Center,
                );
                hits.push((mr, Hit::TrayMore));
            }
            if let Some(b) = &l.border {
                let lx = r.x - px(6.0);
                c.line(lx, cy - r.h / 2.0 + px(5.0), lx, cy + r.h / 2.0 - px(5.0), px(1.0), f.t.resolve(b).into());
            }
            return;
        }
        Body::Barcode => {
            let col = f.col(&l.color, "ink_dim@0.55");
            let mut bx = r.x;
            for b in BARCODE {
                c.fill(RectF::new(bx, r.y, px(b), r.h), Paint::Solid(col));
                bx += px(b) + px(1.5);
            }
        }
        Body::Clock { time, date } => {
            let ink = f.ink(l);
            let tf = f.font(&l.font, "display");
            if date.is_empty() {
                c.text(time, &tf, RectF::new(r.x, r.y + off, r.w, r.h), paint(&ink, true), Align::Center);
            } else {
                c.text(
                    time,
                    &tf,
                    RectF::new(r.x, r.y + px(1.0) + off, r.w, px(15.0)),
                    paint(&ink, true),
                    Align::Center,
                );
                let df = f.font(&l.label_font, "mono");
                c.text(
                    date,
                    &df,
                    RectF::new(r.x, r.y + px(15.0) + off, r.w, px(10.0)),
                    Paint::Solid(f.col(&l.label_color, "ink_dim")),
                    Align::Center,
                );
            }
        }
        Body::Text { label, icon, value, meter: m } => {
            let mut x = r.x + pl;
            let col = f.col(&l.color, "ink");
            if !label.is_empty() {
                let lf = f.font(&l.label_font, "mono");
                let lw = c.g.measure(label, &lf).0;
                c.text(
                    label,
                    &lf,
                    RectF::new(x, r.y + off, lw + px(4.0), r.h),
                    Paint::Solid(f.col(&l.label_color, "ink_faint")),
                    Align::Left,
                );
                x += lw + px(5.0);
            }
            if let Some(ic) = icon {
                let isz = l.icon_size.unwrap_or(14.0);
                let icol = l.icon_color.as_ref().map(|c| f.t.resolve(c).into()).unwrap_or(col);
                draw_icon(c, ic, RectF::new(x, r.y + off, px(isz), r.h), &f.font(&l.icon_font, "icons"), icol);
                x += px(isz + 2.0);
            }
            if let Some(fr) = m {
                let mw = l.meter_width.unwrap_or(26.0);
                let mh = px(l.meter_height.unwrap_or(3.0));
                let st = f.stops(l.meter_fill.as_ref().unwrap_or(&Fill::Even(vec!["accent2".into(), "accent".into()])));
                meter(c, RectF::new(x, cy - mh / 2.0, px(mw), mh), *fr, &st, f.col(&l.meter_track, "#96beff@0.12"));
                x += px(mw + 6.0);
            }
            let ink = f.ink(l);
            c.text(
                value,
                &f.font(&l.font, "mono"),
                RectF::new(x, r.y + off, r.right() - x + px(2.0), r.h),
                paint(&ink, true),
                Align::Left,
            );
        }
        Body::Separator => {
            let bc = f.col(&l.border, "line");
            c.line(r.x + r.w / 2.0, r.y, r.x + r.w / 2.0, r.bottom(), px(1.0), bc);
        }
    }
    if !decor {
        hits.push((r, Hit::Module(i)));
    }
}

/// Whether the module does something on click / wheel or has a tooltip.
fn interactive(c: &ModCfg) -> bool {
    [&c.on_click, &c.on_right_click, &c.on_middle_click, &c.on_scroll_up, &c.on_scroll_down, &c.tooltip]
        .iter()
        .any(|a| a.as_deref().is_some_and(|s| !s.trim().is_empty()))
}

/// Whether a fullscreen app is on this monitor right now (the bar is hidden then).
pub fn fullscreen_on(mon: &MonitorInfo) -> bool {
    let fg = win::foreground();
    fg != 0 && !win::is_shell_window(fg) && win::self_fullscreen(fg, &mon.rect) && val(HWND(fg as _)) != 0
}
