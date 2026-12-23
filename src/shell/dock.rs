//! Dock: pinned apps and running windows, grouped by app (AUMID or exe).
//! Click — focus (again — the next window of that app), middle button or
//! Shift+click — new window, no windows — launch. Icons under the mouse smoothly magnify.
//! The look is the theme's `[dock]` section (`DockStyle`); the defaults are the current look.

use std::collections::HashMap;
use std::time::Instant;

use serde::Deserialize;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Imaging::IWICBitmapSource;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use super::apps::App;
use super::bar::WM_APPBAR;
use super::gfx::{self, Align, Color, Font, Gfx, Paint, RectF, Surface};
use super::icons::{self, Icons};
use crate::config::DockCfg;
use crate::ipc::State;
use crate::monitors::MonitorInfo;
use crate::theme::{ColorRef, Fill, FontSpec, Theme};
use crate::win;

/// The magnification frame (driven by `frames::WM_FRAME`, not a window timer).
pub const T_ANIM: usize = 11;
pub const T_AUTOHIDE: usize = 12;

/// Dock style: the theme's `[dock]` section / the config's `[style.dock]`. Sizes are px at 100%.
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct DockStyle {
    /// Panel background (top to bottom).
    pub panel: Fill,
    pub border: ColorRef,
    pub border_width: f32,
    /// Cut top corners of the panel; 0 — square.
    pub cut: f32,
    /// Panel corner radius (if > 0 — instead of cut corners).
    pub radius: f32,
    /// Glowing line along the bottom edge of the panel (left to right).
    pub underline: Fill,
    pub underline_height: f32,
    /// Separator between pinned apps and the rest.
    pub separator: ColorRef,
    /// Highlight of the icon under the mouse.
    pub hover: ColorRef,
    pub hover_radius: f32,
    /// Dash under the focused app.
    pub focus: ColorRef,
    /// Dots — window count: visible and hidden on other workspaces.
    pub dot: ColorRef,
    pub dot_hidden: ColorRef,
    /// Opacity of a pinned app's icon when it has no windows.
    pub idle_opacity: f32,
    /// Letter tile when there is no icon. The font size follows the icon size.
    pub letter_bg: ColorRef,
    pub letter_fg: ColorRef,
    pub letter_font: FontSpec,
    pub letter_radius: f32,
    /// Label above the icon under the mouse.
    pub label_bg: ColorRef,
    pub label_border: ColorRef,
    pub label_fg: ColorRef,
    pub label_font: FontSpec,
    pub label_radius: f32,
}

impl Default for DockStyle {
    fn default() -> Self {
        let stops = |v: &[(f32, &str)]| Fill::Stops(v.iter().map(|(p, c)| (*p, ColorRef::new(c))).collect());
        DockStyle {
            panel: Fill::Even(vec!["bg2".into(), "bg".into()]),
            border: "line2".into(),
            border_width: 1.0,
            cut: 10.0,
            radius: 0.0,
            underline: stops(&[(0.0, "accent3@0"), (0.3, "accent3"), (0.6, "accent2"), (0.85, "accent"), (1.0, "white@0")]),
            underline_height: 1.5,
            separator: "line2".into(),
            hover: "accent@0.08".into(),
            hover_radius: 4.0,
            focus: "accent".into(),
            dot: "ink".into(),
            dot_hidden: "ink_faint".into(),
            idle_opacity: 0.82,
            letter_bg: "bg2".into(),
            letter_fg: "accent".into(),
            letter_font: FontSpec { family: "display".into(), size: 0.0, weight: 400, italic: false },
            letter_radius: 6.0,
            label_bg: "bg2".into(),
            label_border: "line2".into(),
            label_fg: "ink".into(),
            label_font: FontSpec { family: "sans".into(), size: 12.5, weight: 500, italic: false },
            label_radius: 0.0,
        }
    }
}

/// Dock style with resolved colors (recomputed only after a theme change).
#[derive(Clone, Debug)]
struct Look {
    panel: Vec<(f32, Color)>,
    border: Color,
    border_width: f32,
    cut: f32,
    radius: f32,
    underline: Vec<(f32, Color)>,
    underline_height: f32,
    separator: Color,
    hover: Color,
    hover_radius: f32,
    focus: Color,
    dot: Color,
    dot_hidden: Color,
    idle_opacity: f32,
    letter_bg: Color,
    letter_fg: Color,
    letter_font: FontSpec,
    letter_radius: f32,
    label_bg: Color,
    label_border: Color,
    label_fg: Color,
    label_font: FontSpec,
    label_radius: f32,
}

impl Look {
    fn from_theme(t: &Theme) -> Look {
        let st: DockStyle = t.section("dock");
        let c = |r: &ColorRef| Color::from(t.resolve(r));
        let num = |v: f32, d: f32| if v.is_finite() { v.clamp(0.0, 200.0) } else { d };
        let d = DockStyle::default();
        Look {
            panel: gfx::stops(&t.fill(&st.panel)),
            border: c(&st.border),
            border_width: num(st.border_width, d.border_width),
            cut: num(st.cut, d.cut),
            radius: num(st.radius, d.radius),
            underline: gfx::stops(&t.fill(&st.underline)),
            underline_height: num(st.underline_height, d.underline_height),
            separator: c(&st.separator),
            hover: c(&st.hover),
            hover_radius: num(st.hover_radius, d.hover_radius),
            focus: c(&st.focus),
            dot: c(&st.dot),
            dot_hidden: c(&st.dot_hidden),
            idle_opacity: if st.idle_opacity.is_finite() { st.idle_opacity.clamp(0.0, 1.0) } else { d.idle_opacity },
            letter_bg: c(&st.letter_bg),
            letter_fg: c(&st.letter_fg),
            letter_font: t.font_or(&st.letter_font, "display"),
            letter_radius: num(st.letter_radius, d.letter_radius),
            label_bg: c(&st.label_bg),
            label_border: c(&st.label_border),
            label_fg: c(&st.label_fg),
            label_font: t.font_or(&st.label_font, "sans"),
            label_radius: num(st.label_radius, d.label_radius),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub name: String,
    /// What to launch a new window with.
    pub launch: Option<String>,
    pub pinned: bool,
    /// The app's windows (in core state order).
    pub windows: Vec<isize>,
    pub focused: bool,
    /// How many windows are visible now (on shown workspaces).
    pub visible: usize,
    icon_path: Option<String>,
}

/// What a window calls itself: AUMID and full exe path (cached for the window's lifetime).
#[derive(Default)]
pub struct Identity {
    cache: HashMap<isize, (Option<String>, String)>,
}

impl Identity {
    fn of(&mut self, h: isize) -> (Option<String>, String) {
        self.cache
            .entry(h)
            .or_insert_with(|| (icons::app_id(h), icons::process_path(h).unwrap_or_default().to_lowercase()))
            .clone()
    }
    pub fn retain(&mut self, alive: impl Fn(isize) -> bool) {
        self.cache.retain(|h, _| alive(*h));
    }
}

/// Whether a window belongs to the app with this AppsFolder id (AUMID, {GUID}\… path, or *.exe).
pub(crate) fn app_matches(app_id: &str, aumid: Option<&str>, exe: &str) -> bool {
    if aumid.is_some_and(|a| a.eq_ignore_ascii_case(app_id)) {
        return true;
    }
    // Explorer windows have no AUMID in the property store
    if aumid.is_none() && app_id.eq_ignore_ascii_case("Microsoft.Windows.Explorer") {
        return exe.ends_with("\\explorer.exe");
    }
    let tail = if app_id.starts_with('{') { app_id.split_once('\\').map(|x| x.1).unwrap_or(app_id) } else { app_id };
    let tail = tail.to_lowercase().replace('/', "\\");
    if tail.ends_with(".exe") && !exe.is_empty() {
        return exe.ends_with(&tail) || exe.rsplit('\\').next() == Some(tail.as_str());
    }
    false
}

/// Find a pinned app in the catalog: exact name, then id, then exe.
fn resolve_pin(spec: &str, catalog: &[App]) -> Option<App> {
    let s = spec.trim();
    catalog
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(s))
        .or_else(|| catalog.iter().find(|a| a.id.eq_ignore_ascii_case(s)))
        .or_else(|| {
            let low = s.to_lowercase();
            low.ends_with(".exe").then(|| catalog.iter().find(|a| a.id.to_lowercase().ends_with(&low))).flatten()
        })
        .cloned()
        .or_else(|| s.to_lowercase().ends_with(".exe").then(|| App { name: s.trim_end_matches(".exe").into(), id: s.into() }))
}

/// Build the dock list: pinned first (in config order), then the other running apps.
pub fn build_items(cfg: &DockCfg, st: &State, ident: &mut Identity, catalog: &[App]) -> Vec<Item> {
    let shown: Vec<usize> = st.monitors.iter().map(|m| m.ws).collect();
    let mut all: Vec<(isize, bool)> = vec![];
    for ws in &st.workspaces {
        for w in &ws.windows {
            all.push((w.hwnd, shown.contains(&ws.n)));
        }
    }
    let mut taken = vec![false; all.len()];
    let mut items = vec![];
    for spec in &cfg.pinned {
        let Some(app) = resolve_pin(spec, catalog) else { continue };
        let low = app.id.to_lowercase();
        let bare_exe = low.ends_with(".exe") && !app.id.contains('\\') && !app.id.starts_with('{');
        let mut it = Item {
            name: app.name.clone(),
            launch: Some(if bare_exe { app.id.clone() } else { app.target() }),
            pinned: true,
            windows: vec![],
            focused: false,
            visible: 0,
            // for a bare exe name, take the icon from the window
            icon_path: (!bare_exe).then(|| app.target()),
        };
        for (i, (h, vis)) in all.iter().enumerate() {
            if taken[i] {
                continue;
            }
            let (aumid, exe) = ident.of(*h);
            if app_matches(&app.id, aumid.as_deref(), &exe) {
                taken[i] = true;
                it.windows.push(*h);
                it.visible += *vis as usize;
            }
        }
        items.push(it);
    }
    // the remaining windows — grouped by AUMID or exe
    let mut groups: Vec<(String, Item)> = vec![];
    for (i, (h, vis)) in all.iter().enumerate() {
        if taken[i] {
            continue;
        }
        let (aumid, exe) = ident.of(*h);
        let key = aumid.clone().unwrap_or_else(|| exe.clone());
        let pos = groups.iter().position(|(k, _)| *k == key);
        let it = match pos {
            Some(p) => &mut groups[p].1,
            None => {
                let name = aumid
                    .as_deref()
                    .and_then(|a| catalog.iter().find(|x| x.id.eq_ignore_ascii_case(a)).map(|x| x.name.clone()))
                    .or_else(|| catalog.iter().find(|x| app_matches(&x.id, None, &exe)).map(|x| x.name.clone()))
                    .unwrap_or_else(|| {
                        let stem = exe.rsplit('\\').next().unwrap_or("").trim_end_matches(".exe").to_string();
                        if stem.is_empty() { win::title(*h) } else { stem }
                    });
                let launch = match &aumid {
                    Some(a) if a.contains('!') => Some(format!("shell:AppsFolder\\{a}")),
                    _ if !exe.is_empty() => Some(exe.clone()),
                    _ => None,
                };
                groups.push((key, Item { name, launch, pinned: false, windows: vec![], focused: false, visible: 0, icon_path: None }));
                &mut groups.last_mut().unwrap().1
            }
        };
        it.windows.push(*h);
        it.visible += *vis as usize;
    }
    items.extend(groups.into_iter().map(|(_, i)| i));
    for it in &mut items {
        it.focused = st.focused.is_some_and(|f| it.windows.contains(&f));
    }
    items
}

pub struct Dock {
    pub hwnd: HWND,
    pub mon: MonitorInfo,
    s: f32,
    w: i32,
    h: i32,
    reserve: i32,
    surf: Option<Surface>,
    appbar: bool,
    pub hidden: bool,
    autohide: bool,
    /// autohide: currently shown
    pub shown: bool,
    pub items: Vec<Item>,
    hits: Vec<(RectF, usize)>,
    pub hover: Option<usize>,
    mouse_x: Option<f32>,
    anim_x: f32,
    anim_amt: f32,
    /// The last animation frame, while the magnification moves.
    anim_at: Option<Instant>,
    last_sig: u64,
    icon_size: f32,
    magnify: f32,
    /// Style and the theme generation it was computed from.
    look: Option<(u64, Look)>,
}

unsafe extern "system" fn dock_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if let Some(r) = super::dock_message(h, m, wp, lp) {
        return r;
    }
    unsafe { DefWindowProcW(h, m, wp, lp) }
}

impl Dock {
    pub fn new(g: &Gfx, mon: MonitorInfo, cfg: &DockCfg) -> Option<Dock> {
        let hwnd = gfx::create_layered(w!("TesselDock"), "tessel dock", Some(dock_proc), true, true)?;
        let s = mon.dpi as f32 / 96.0;
        let icon = cfg.icon_size.clamp(16.0, 128.0);
        let magnify = cfg.magnify.clamp(1.0, 2.0);
        let panel_h = icon + 22.0;
        let reserve = ((panel_h + 8.0) * s).round() as i32;
        let h = ((panel_h + 8.0 + icon * (magnify - 1.0) + 34.0) * s).round() as i32;
        let w = mon.rect.w;
        let mut d = Dock {
            hwnd,
            mon,
            s,
            w,
            h,
            reserve,
            surf: Surface::new(g, w, h),
            appbar: false,
            hidden: false,
            autohide: cfg.autohide,
            shown: !cfg.autohide,
            items: vec![],
            hits: vec![],
            hover: None,
            mouse_x: None,
            anim_x: 0.0,
            anim_amt: 0.0,
            anim_at: None,
            last_sig: 0,
            icon_size: icon,
            magnify,
            look: None,
        };
        if !d.autohide {
            let mut a = d.appbar_data();
            unsafe {
                d.appbar = SHAppBarMessage(ABM_NEW, &mut a) != 0;
            }
        }
        d.reposition();
        Some(d)
    }

    fn appbar_data(&self) -> APPBARDATA {
        let r = &self.mon.rect;
        APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            uCallbackMessage: WM_APPBAR,
            uEdge: ABE_BOTTOM,
            rc: RECT { left: r.x, top: r.y + r.h - self.reserve, right: r.x + r.w, bottom: r.y + r.h },
            lParam: LPARAM(0),
        }
    }

    pub fn reposition(&mut self) {
        let mut d = self.appbar_data();
        unsafe {
            if self.appbar {
                SHAppBarMessage(ABM_QUERYPOS, &mut d);
                d.rc.top = d.rc.bottom - self.reserve;
                SHAppBarMessage(ABM_SETPOS, &mut d);
            }
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                d.rc.left,
                d.rc.bottom - self.h,
                self.w,
                self.h,
                SWP_NOACTIVATE | if self.hidden { SWP_HIDEWINDOW } else { SWP_SHOWWINDOW },
            );
        }
        self.last_sig = 0;
    }

    pub fn set_hidden(&mut self, hidden: bool) {
        if hidden == self.hidden {
            return;
        }
        self.hidden = hidden;
        unsafe {
            let _ = ShowWindow(self.hwnd, if hidden { SW_HIDE } else { SW_SHOWNOACTIVATE });
            if !hidden {
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
        self.last_sig = 0;
    }

    pub fn destroy(&mut self) {
        unsafe {
            if self.appbar {
                let mut d = self.appbar_data();
                SHAppBarMessage(ABM_REMOVE, &mut d);
                self.appbar = false;
            }
            let _ = DestroyWindow(self.hwnd);
        }
    }

    pub fn hit(&self, x: i32, y: i32) -> Option<usize> {
        self.hits.iter().find(|(r, _)| r.contains(x as f32, y as f32)).map(|(_, i)| *i)
    }

    /// The mouse moves over the dock (None — it left).
    pub fn mouse(&mut self, pos: Option<(i32, i32)>) -> bool {
        let x = pos.map(|p| p.0 as f32);
        let hover = pos.and_then(|(x, y)| self.hit(x, y));
        let mut changed = hover != self.hover;
        self.hover = hover;
        if let Some(x) = x
            && self.mouse_x.is_none()
        {
            self.anim_x = x;
        }
        if x != self.mouse_x {
            changed = true;
        }
        self.mouse_x = x;
        if self.autohide {
            if pos.is_some() && !self.shown {
                self.shown = true;
                changed = true;
            }
            unsafe {
                if pos.is_none() {
                    SetTimer(Some(self.hwnd), T_AUTOHIDE, 700, None);
                } else {
                    let _ = KillTimer(Some(self.hwnd), T_AUTOHIDE);
                }
            }
        }
        if changed {
            self.kick();
        }
        changed
    }

    pub fn autohide_tick(&mut self) -> bool {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), T_AUTOHIDE);
        }
        if self.autohide && self.mouse_x.is_none() && self.shown {
            self.shown = false;
            self.last_sig = 0;
            return true;
        }
        false
    }

    /// Animate from the next display frame on (`frames::WM_FRAME`).
    fn kick(&mut self) {
        if self.anim_at.is_none() {
            self.anim_at = Some(Instant::now());
            crate::frames::start(crate::win::val(self.hwnd));
        }
    }

    /// One display frame of the magnification; it follows the time since the last frame, so it
    /// moves as fast at 60 Hz as at 180 Hz. Stops once everything has settled.
    pub fn anim_tick(&mut self) -> bool {
        let h = crate::win::val(self.hwnd);
        crate::frames::handled(h);
        let now = Instant::now();
        let dt = self.anim_at.map(|t| (now - t).as_secs_f32() * 1000.0).unwrap_or(16.0);
        self.anim_at = Some(now);
        let target_amt = if self.mouse_x.is_some() && self.magnify > 1.0 { 1.0 } else { 0.0 };
        let tx = self.mouse_x.unwrap_or(self.anim_x);
        self.anim_x += (tx - self.anim_x) * crate::frames::smooth(0.45, dt);
        self.anim_amt += (target_amt - self.anim_amt) * crate::frames::smooth(0.3, dt);
        let settled = (tx - self.anim_x).abs() < 0.5 && (target_amt - self.anim_amt).abs() < 0.01;
        if settled {
            self.anim_x = tx;
            self.anim_amt = target_amt;
            self.anim_at = None;
            crate::frames::stop(h);
        }
        self.last_sig = 0;
        true
    }

    pub fn render(&mut self, g: &Gfx, icons: &mut Icons, items: &[Item], force: bool) {
        if self.hidden {
            return;
        }
        // state signature: if nothing changed, don't draw
        let mut sig: u64 = 1469598103934665603;
        let mut mix = |v: u64| sig = (sig ^ v).wrapping_mul(1099511628211);
        for it in items {
            for b in it.name.bytes() {
                mix(b as u64);
            }
            mix(it.windows.len() as u64 * 7 + it.visible as u64 * 3 + it.focused as u64);
        }
        mix(self.hover.map_or(999, |h| h as u64));
        mix(self.shown as u64);
        let theme_gen = crate::theme::generation();
        mix(theme_gen);
        if !force && sig == self.last_sig {
            return;
        }
        self.last_sig = sig;
        self.items = items.to_vec();
        if self.look.as_ref().is_none_or(|(g, _)| *g != theme_gen) {
            self.look = Some((theme_gen, Look::from_theme(&crate::theme::current())));
        }
        let Some((_, lk)) = self.look.clone() else { return };
        let s = self.s;
        let px = |v: f32| v * s;
        let base = px(self.icon_size);
        let slot = base + px(12.0);
        let n = items.len();
        // magnification: Gaussian-like around the mouse
        let total_base = n as f32 * slot;
        let x0_base = (self.w as f32 - total_base) / 2.0;
        let amt = self.anim_amt;
        let scales: Vec<f32> = (0..n)
            .map(|i| {
                let cx = x0_base + (i as f32 + 0.5) * slot;
                let d = (cx - self.anim_x).abs() / (slot * 2.2);
                1.0 + (self.magnify - 1.0) * amt * (1.0 - d * d).max(0.0)
            })
            .collect();
        let widths: Vec<f32> = scales.iter().map(|k| slot + base * (k - 1.0)).collect();
        let total: f32 = widths.iter().sum();
        let panel_w = total + px(16.0);
        let panel_h = base + px(22.0);
        let hf = self.h as f32;
        let panel = RectF::new((self.w as f32 - panel_w) / 2.0, hf - px(6.0) - panel_h, panel_w, panel_h);
        // icons
        // at rest in their own size; under the mouse from the largest one (both are cached)
        let mut load = |req: i32| -> Vec<Option<IWICBitmapSource>> {
            items
                .iter()
                .map(|it| match (&it.icon_path, it.windows.first()) {
                    (Some(p), _) => icons.for_path(g, p, req).or_else(|| it.windows.first().and_then(|h| icons.for_window(g, *h, req))),
                    (None, Some(h)) => icons.for_window(g, *h, req),
                    _ => None,
                })
                .collect()
        };
        let pics = load(base.round() as i32);
        let big = load((base * self.magnify).round() as i32);
        let Some(surf) = self.surf.take() else { return };
        let mut hits = vec![];
        let (shown, autohide, hover) = (self.shown, self.autohide, self.hover);
        let (wi, mon_x, mon_bottom) = (self.w, self.mon.rect.x, self.mon.rect.y + self.mon.rect.h);
        surf.present(g, self.hwnd, mon_x, mon_bottom - self.h, |c| {
            if autohide && !shown {
                // strip at the bottom that catches the mouse (alpha 1 — invisible, but not transparent to clicks)
                c.fill(RectF::new(panel.x, hf - px(3.0), panel.w, px(3.0)), Paint::Solid(Color(0.0, 0.0, 0.0, 0.01)));
                return;
            }
            let cut = px(lk.cut);
            let (x0, y0, x1, y1) = (panel.x, panel.y, panel.right(), panel.bottom());
            let stroke = (lk.border_width > 0.0).then_some((px(lk.border_width), lk.border));
            if lk.radius > 0.0 {
                c.fill_round(panel, px(lk.radius), gfx::paint_v(&lk.panel));
                if let Some((w, col)) = stroke {
                    c.stroke_round(panel, px(lk.radius), w, Paint::Solid(col));
                }
            } else {
                c.polygon(
                    &[(x0 + cut, y0), (x1 - cut, y0), (x1, y0 + cut), (x1, y1), (x0, y1), (x0, y0 + cut)],
                    Some(gfx::paint_v(&lk.panel)),
                    stroke,
                );
            }
            if lk.underline_height > 0.0 {
                c.fill(
                    RectF::new(x0 + px(18.0), y1 - px(lk.underline_height), panel.w - px(36.0), px(lk.underline_height)),
                    gfx::paint_h(&lk.underline),
                );
            }
            let mut x = panel.x + px(8.0);
            let mut sep_drawn = false;
            for (i, it) in items.iter().enumerate() {
                if !it.pinned && !sep_drawn && i > 0 {
                    // separator between pinned apps and the rest
                    c.line(x, panel.y + px(10.0), x, panel.bottom() - px(10.0), px(1.0), lk.separator);
                    sep_drawn = true;
                }
                if !it.pinned {
                    sep_drawn = true;
                }
                let k = scales[i];
                let wslot = widths[i];
                let sz = base * k;
                let ix = x + (wslot - sz) / 2.0;
                let iy = panel.bottom() - px(11.0) - sz;
                let hit = RectF::new(x, panel.y, wslot, panel.h);
                if hover == Some(i) {
                    c.fill_round(
                        RectF::new(x + px(2.0), panel.y + px(3.0), wslot - px(4.0), panel.h - px(6.0)),
                        px(lk.hover_radius),
                        Paint::Solid(lk.hover),
                    );
                }
                match &pics[i] {
                    Some(img) => {
                        let (r, opacity) = (RectF::new(ix, iy, sz, sz), if it.windows.is_empty() { lk.idle_opacity } else { 1.0 });
                        if k > 1.0 {
                            c.image_free(big[i].as_ref().unwrap_or(img), r, opacity);
                        } else {
                            c.image(img, r, opacity);
                        }
                    }
                    None => {
                        let f = Font::from_spec(&FontSpec { size: sz * 0.45, ..lk.letter_font.clone() }, 1.0);
                        let letter: String = it.name.chars().take(1).collect::<String>().to_uppercase();
                        c.fill_round(RectF::new(ix, iy, sz, sz), px(lk.letter_radius), Paint::Solid(lk.letter_bg));
                        c.text(&letter, &f, RectF::new(ix, iy, sz, sz), Paint::Solid(lk.letter_fg), Align::Center);
                    }
                }
                // indicators: a dash for focus, dots for window count
                let cx = x + wslot / 2.0;
                let dy = panel.bottom() - px(5.0);
                if it.focused {
                    c.fill_round(RectF::new(cx - px(9.0), dy - px(1.5), px(18.0), px(3.0)), px(1.5), Paint::Solid(lk.focus));
                } else if !it.windows.is_empty() {
                    let nd = it.windows.len().min(3);
                    for d in 0..nd {
                        let ox = (d as f32 - (nd as f32 - 1.0) / 2.0) * px(6.0);
                        let col = if it.visible > 0 { lk.dot } else { lk.dot_hidden };
                        c.ellipse(cx + ox, dy, px(1.7), col);
                    }
                }
                hits.push((hit, i));
                x += wslot;
            }
            // label above the icon under the mouse
            if let Some(i) = hover
                && let Some(it) = items.get(i)
                && let Some((r, _)) = hits.iter().find(|(_, j)| *j == i)
            {
                let f = Font::from_spec(&lk.label_font, s);
                let label = if it.windows.len() > 1 { format!("{}  ·  {}", it.name, it.windows.len()) } else { it.name.clone() };
                let (tw, _) = c.g.measure(&label, &f);
                let lw = tw + px(20.0);
                let lx = (r.x + r.w / 2.0 - lw / 2.0).clamp(px(4.0), wi as f32 - lw - px(4.0));
                let ly = panel.y - base * (k_max(&scales) - 1.0) - px(30.0);
                let lr = RectF::new(lx, ly, lw, px(22.0));
                if lk.label_radius > 0.0 {
                    c.fill_round(lr, px(lk.label_radius), Paint::Solid(lk.label_bg));
                } else {
                    c.fill(lr, Paint::Solid(lk.label_bg));
                }
                c.stroke_round(lr, px(lk.label_radius), px(1.0), Paint::Solid(lk.label_border));
                c.text(&label, &f, lr, Paint::Solid(lk.label_fg), Align::Center);
            }
        });
        self.surf = Some(surf);
        self.hits = hits;
    }

    /// Icon rectangle (screen coordinates) — for the tray menu and such.
    pub fn item_rect(&self, i: usize) -> Option<RECT> {
        let (r, _) = self.hits.iter().find(|(_, j)| *j == i)?;
        let ox = self.mon.rect.x;
        let oy = self.mon.rect.y + self.mon.rect.h - self.h;
        Some(RECT { left: ox + r.x as i32, top: oy + r.y as i32, right: ox + r.right() as i32, bottom: oy + r.bottom() as i32 })
    }
}

fn k_max(v: &[f32]) -> f32 {
    v.iter().cloned().fold(1.0, f32::max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_windows_to_apps() {
        assert!(app_matches("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"), ""));
        assert!(app_matches(
            "{6D809377-6AF0-444B-8957-A3773F02200E}\\Notepad++\\notepad++.exe",
            None,
            "c:\\program files\\notepad++\\notepad++.exe"
        ));
        assert!(!app_matches("{6D809377-6AF0-444B-8957-A3773F02200E}\\Notepad++\\notepad++.exe", None, "c:\\x\\other.exe"));
        assert!(app_matches("wt.exe", None, "c:\\users\\x\\appdata\\local\\microsoft\\windowsapps\\wt.exe"));
        assert!(app_matches("Chrome", Some("chrome"), "c:\\x\\chrome.exe"));
        assert!(!app_matches("Chrome", None, "c:\\x\\chrome.exe"));
        assert!(app_matches("Microsoft.Windows.Explorer", None, "c:\\windows\\explorer.exe"));
    }

    #[test]
    fn pins_resolve() {
        let cat = vec![
            App { name: "Terminal".into(), id: "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into() },
            App { name: "Notepad++".into(), id: "{6D809377-6AF0-444B-8957-A3773F02200E}\\Notepad++\\notepad++.exe".into() },
        ];
        assert_eq!(resolve_pin("terminal", &cat).unwrap().name, "Terminal");
        assert_eq!(resolve_pin("notepad++.exe", &cat).unwrap().name, "Notepad++");
        assert_eq!(resolve_pin("foo.exe", &cat).unwrap().id, "foo.exe");
        assert!(resolve_pin("Nope", &cat).is_none());
    }
}
