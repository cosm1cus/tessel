//! Popups of the bar modules (`on_click = "popup"`): a calendar under the clock, the sound
//! mixer under the volume, the network under the network, the CPU, memory and GPU monitors.
//! One window, drawn with the launcher's theme; Esc, a click elsewhere or a second click on
//! the module closes it. Each popup is a `Content` drawn through the small `Ui` toolkit.

pub mod calendar;
pub mod gpu;
pub mod network;
pub mod notes;
pub mod sound;
pub mod system;

use std::time::Instant;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use super::gfx::{self, Align, Canvas, Color, Font, Gfx, Paint, RectF, Surface};
use super::launcher::style::{LauncherStyle, Look, draw_panel, paint};
use super::sysinfo::SysInfo;
use crate::monitors::{self, MonitorInfo};
use crate::win;

/// Which popup.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Calendar,
    Sound,
    Network,
    Cpu,
    Memory,
    Gpu,
    Notifications,
}

impl Kind {
    /// By the name `popup <name>` uses.
    pub fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "calendar" => Kind::Calendar,
            "sound" => Kind::Sound,
            "network" => Kind::Network,
            "cpu" => Kind::Cpu,
            "memory" => Kind::Memory,
            "gpu" => Kind::Gpu,
            "notifications" | "notify" => Kind::Notifications,
            _ => return None,
        })
    }

    /// The bar module it opens from.
    pub fn module(self) -> super::modules::Kind {
        use super::modules::Kind as M;
        match self {
            Kind::Calendar => M::Clock,
            Kind::Sound => M::Volume,
            Kind::Network => M::Net,
            Kind::Cpu => M::Cpu,
            Kind::Memory => M::Mem,
            Kind::Gpu => M::Gpu,
            Kind::Notifications => M::Notify,
        }
    }

    /// The popup of a bar module type, if it has one.
    pub fn of_module(k: super::modules::Kind) -> Option<Kind> {
        use super::modules::Kind as M;
        Some(match k {
            M::Clock => Kind::Calendar,
            M::Volume => Kind::Sound,
            M::Net => Kind::Network,
            M::Cpu => Kind::Cpu,
            M::Mem => Kind::Memory,
            M::Gpu => Kind::Gpu,
            M::Notify => Kind::Notifications,
            _ => return None,
        })
    }
}

/// What a popup asks for after a click.
pub enum Reply {
    None,
    Redraw,
    Close,
}

/// What popups can reach.
pub struct Ctx<'a> {
    pub sys: &'a mut SysInfo,
}

pub trait Content {
    /// Width in logical pixels.
    fn width(&self) -> f32 {
        330.0
    }
    /// Lay out and draw. Called twice per frame (to measure, then to draw): no side effects.
    fn draw(&mut self, ui: &mut Ui, ctx: &Ctx);
    fn click(&mut self, _id: u32, _ctx: &mut Ctx) -> Reply {
        Reply::None
    }
    /// The wheel over `id` (or over nothing); true = redraw.
    fn wheel(&mut self, _id: Option<u32>, _up: bool, _ctx: &mut Ctx) -> bool {
        false
    }
    /// A slider was dragged to `frac` (0…1).
    fn slide(&mut self, _id: u32, _frac: f32, _ctx: &mut Ctx) {}
    /// A key (Esc is handled before); true = redraw.
    fn key(&mut self, _vk: VIRTUAL_KEY, _ctx: &mut Ctx) -> bool {
        false
    }
    /// Once a second while open (refresh live data).
    fn tick(&mut self, _ctx: &mut Ctx) {}
}

/// Open a settings page, program or file (a button in a popup).
pub fn open(target: &str) {
    super::run_file(target, "", false);
}

// ---------- the toolkit ----------

/// Lays out rows from the top; draws them when it has a canvas (the second pass).
pub struct Ui<'a, 'c> {
    pub c: Option<&'a mut Canvas<'c>>,
    pub lk: &'a Look,
    pub col: Colors,
    pub g: &'a Gfx,
    /// Content box (physical pixels).
    pub x: f32,
    pub w: f32,
    pub y: f32,
    hover: Option<(f32, f32)>,
    pub hits: Vec<(RectF, u32)>,
    pub sliders: Vec<(RectF, u32)>,
    /// The window's height (infinite while measuring): content taller than this scrolls.
    pub view_h: f32,
}

impl Ui<'_, '_> {
    pub fn px(&self, v: f32) -> f32 {
        self.lk.px(v)
    }

    pub fn hovered(&self, r: RectF) -> bool {
        self.hover.is_some_and(|(x, y)| r.contains(x, y))
    }

    pub fn gap(&mut self, v: f32) {
        self.y += self.px(v);
    }

    fn line_h(&self, f: &Font) -> f32 {
        self.g.measure("Ag", f).1
    }

    pub fn text_w(&self, s: &str, f: &Font) -> f32 {
        self.g.measure(s, f).0
    }

    /// A font of the theme, resized.
    pub fn sized(f: &Font, k: f32) -> Font {
        Font { size: f.size * k, ..*f }
    }

    pub fn text_at(&mut self, s: &str, f: &Font, r: RectF, col: Color, a: Align) {
        if let Some(c) = self.c.as_mut() {
            c.text(s, f, r, Paint::Solid(col), a);
        }
    }

    pub fn fill(&mut self, r: RectF, radius: f32, col: Color) {
        if let Some(c) = self.c.as_mut() {
            if radius > 0.0 { c.fill_round(r, radius, Paint::Solid(col)) } else { c.fill(r, Paint::Solid(col)) }
        }
    }

    /// The popup's title, with an optional link on the right (e.g. "Settings").
    pub fn title(&mut self, text: &str, link: Option<(u32, &str)>) {
        let f = Self::sized(&self.lk.f_query, 0.8);
        let h = self.line_h(&f) + self.px(6.0);
        let (x, y, w) = (self.x, self.y, self.w);
        self.text_at(text, &f, RectF::new(x, y, w, h), self.lk.text, Align::Left);
        if let Some((id, l)) = link {
            let lf = self.lk.f_footer;
            let lw = self.text_w(l, &lf) + self.px(12.0);
            let r = RectF::new(x + w - lw, y, lw, h);
            let col = if self.hovered(r) { self.lk.accent } else { self.lk.hint };
            self.text_at(l, &lf, r, col, Align::Right);
            self.hits.push((r, id));
        }
        self.y += h;
        let line = RectF::new(x, self.y + self.px(2.0), w, self.px(1.0));
        if let Some(c) = self.c.as_mut() {
            c.fill(line, paint(&self.lk.head_line, false));
        }
        self.y += self.px(10.0);
    }

    /// A small section heading.
    pub fn heading(&mut self, text: &str) {
        let f = self.lk.f_tab;
        let h = self.line_h(&f) + self.px(6.0);
        let (x, y, w) = (self.x, self.y, self.w);
        self.text_at(text, &f, RectF::new(x, y, w, h), self.lk.accent, Align::Left);
        self.y += h;
    }

    /// "label ........ value".
    pub fn row(&mut self, label: &str, value: &str) {
        let (lf, vf) = (self.lk.f_title, self.lk.f_sub);
        let h = self.line_h(&lf).max(self.line_h(&vf)) + self.px(6.0);
        let (x, y, w) = (self.x, self.y, self.w);
        // the label gives way to the value (it is cut with "…")
        let lw = (w - self.text_w(value, &vf) - self.px(12.0)).max(w * 0.3);
        self.text_at(label, &lf, RectF::new(x, y, lw, h), self.lk.dim, Align::Left);
        self.text_at(value, &vf, RectF::new(x, y, w, h), self.lk.text, Align::Right);
        self.y += h;
    }

    /// A clickable line: a mark when `on`, the text, a dim note on the right.
    pub fn item(&mut self, id: u32, text: &str, note: &str, on: bool) {
        let (f, nf) = (self.lk.f_title, self.lk.f_sub);
        let h = self.line_h(&f) + self.px(12.0);
        let r = RectF::new(self.x - self.px(8.0), self.y, self.w + self.px(16.0), h);
        if self.hovered(r)
            && let Some(c) = self.c.as_mut()
        {
            c.fill_round(r, self.lk.px(4.0), paint(&self.lk.selection, false));
        }
        let mark = self.px(18.0);
        if on {
            let d = self.px(6.0);
            let (cx, cy) = (self.x + d, self.y + h / 2.0);
            if let Some(c) = self.c.as_mut() {
                c.ellipse(cx, cy, d / 2.0 + self.lk.px(1.0), self.col.mark);
            }
        }
        let nw = if note.is_empty() { 0.0 } else { self.text_w(note, &nf) + self.px(10.0) };
        let tr = RectF::new(self.x + mark, self.y, self.w - mark - nw, h);
        let col = if on { self.lk.text_sel } else { self.lk.text };
        self.text_at(text, &f, tr, col, Align::Left);
        if !note.is_empty() {
            self.text_at(note, &nf, RectF::new(self.x, self.y, self.w, h), self.lk.hint, Align::Right);
        }
        self.hits.push((r, id));
        self.y += h;
    }

    /// A horizontal slider (0…1) with a label and the value on the right.
    pub fn slider(&mut self, id: u32, frac: f32, label: &str, value: &str) {
        let f = self.lk.f_title;
        let lh = self.line_h(&f) + self.px(4.0);
        let (x, w) = (self.x, self.w);
        if !label.is_empty() {
            let y = self.y;
            let vf = self.lk.f_sub;
            let lw = (w - self.text_w(value, &vf) - self.px(12.0)).max(w * 0.3);
            self.text_at(label, &f, RectF::new(x, y, lw, lh), self.lk.dim, Align::Left);
            self.text_at(value, &vf, RectF::new(x, y, w, lh), self.lk.text, Align::Right);
            self.y += lh;
        }
        let th = self.px(22.0);
        let track = RectF::new(x, self.y, w, th);
        let frac = frac.clamp(0.0, 1.0);
        let bar_h = self.px(4.0);
        let by = self.y + (th - bar_h) / 2.0;
        let knob = self.px(7.0) + if self.hovered(track) { self.px(1.5) } else { 0.0 };
        let kx = x + knob + (w - 2.0 * knob) * frac;
        if let Some(c) = self.c.as_mut() {
            c.fill_round(RectF::new(x, by, w, bar_h), bar_h / 2.0, Paint::Solid(self.lk.sep));
            c.fill_round(RectF::new(x, by, kx - x, bar_h), bar_h / 2.0, Paint::Solid(self.lk.accent));
            c.ellipse(kx, self.y + th / 2.0, knob, self.lk.accent);
            c.ellipse(kx, self.y + th / 2.0, knob * 0.45, self.lk.text_sel);
        }
        self.sliders.push((RectF::new(x + knob, self.y, w - 2.0 * knob, th), id));
        self.hits.push((track, id));
        self.y += th + self.px(4.0);
    }

    /// An area graph of `v` (oldest first) scaled to `max`, with two corner labels.
    pub fn graph(&mut self, v: &[f32], max: f32, col: Color, left: &str, right: &str) {
        let h = self.px(54.0);
        let (x, y, w) = (self.x, self.y, self.w);
        let r = RectF::new(x, y, w, h);
        if let Some(c) = self.c.as_mut() {
            c.fill_round(r, self.lk.px(4.0), Paint::Solid(self.lk.sep.alpha(0.35)));
            for k in 1..4 {
                let gy = y + h * k as f32 / 4.0;
                c.line(x, gy, x + w, gy, 1.0, self.lk.sep.alpha(0.5));
            }
        }
        if v.len() >= 2 && max > 0.0 {
            let n = v.len();
            let step = w / (n - 1) as f32;
            let pt = |i: usize| (x + step * i as f32, y + h - (v[i] / max).clamp(0.0, 1.0) * (h - self.px(2.0)));
            let mut area: Vec<(f32, f32)> = (0..n).map(pt).collect();
            let line = area.clone();
            area.push((x + w, y + h));
            area.push((x, y + h));
            if let Some(c) = self.c.as_mut() {
                c.polygon(&area, Some(Paint::Solid(col.alpha(0.22))), None);
                c.polyline(&line, self.lk.px(1.5), Paint::Solid(col));
            }
        }
        let f = self.lk.f_footer;
        let lh = self.line_h(&f) + self.px(2.0);
        let inner = RectF::new(x + self.px(6.0), y + self.px(2.0), w - self.px(12.0), lh);
        self.text_at(left, &f, inner, self.lk.hint, Align::Left);
        self.text_at(right, &f, inner, self.lk.hint, Align::Right);
        self.y += h + self.px(6.0);
    }

    /// A row of buttons sharing the width.
    pub fn buttons(&mut self, list: &[(u32, &str)]) {
        if list.is_empty() {
            return;
        }
        let f = self.lk.f_sub;
        let h = self.line_h(&f) + self.px(14.0);
        let gap = self.px(8.0);
        let bw = (self.w - gap * (list.len() - 1) as f32) / list.len() as f32;
        for (i, (id, label)) in list.iter().enumerate() {
            let r = RectF::new(self.x + i as f32 * (bw + gap), self.y, bw, h);
            let hov = self.hovered(r);
            if let Some(c) = self.c.as_mut() {
                let fillc = if hov { self.lk.accent.alpha(0.22) } else { self.lk.sep.alpha(0.45) };
                c.fill_round(r, self.lk.px(5.0), Paint::Solid(fillc));
                c.stroke_round(r, self.lk.px(5.0), 1.0, Paint::Solid(if hov { self.lk.accent } else { self.lk.sep }));
            }
            self.text_at(label, &f, r, if hov { self.lk.text_sel } else { self.lk.text }, Align::Center);
            self.hits.push((r, *id));
        }
        self.y += h;
    }

    pub fn sep(&mut self) {
        self.y += self.px(6.0);
        let r = RectF::new(self.x, self.y, self.w, 1.0);
        let col = self.lk.sep;
        self.fill(r, 0.0, col);
        self.y += self.px(8.0);
    }

    /// A dim line of text (hints, errors).
    pub fn note(&mut self, text: &str) {
        let f = self.lk.f_footer;
        let h = self.line_h(&f) + self.px(6.0);
        let (x, y, w) = (self.x, self.y, self.w);
        self.text_at(text, &f, RectF::new(x, y, w, h), self.lk.hint, Align::Left);
        self.y += h;
    }
}

// ---------- the window ----------

const T_TICK: usize = 1;

/// `[popup]` in the theme: the colors the popups add to the launcher's look.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
pub struct PopupStyle {
    /// The circle on today in the calendar, and its digit (unset: the launcher's accent and the
    /// panel's darkest color).
    pub today: Option<crate::theme::ColorRef>,
    pub today_text: Option<crate::theme::ColorRef>,
    /// Graph lines: the main one (CPU, memory, download) and the second (upload).
    pub graph: Option<crate::theme::ColorRef>,
    pub graph2: Option<crate::theme::ColorRef>,
    /// The dot on the chosen item (output device, connected network).
    pub mark: Option<crate::theme::ColorRef>,
}

/// `[popup]` resolved for drawing.
#[derive(Clone, Copy)]
pub struct Colors {
    pub today: Color,
    pub today_text: Color,
    pub graph: Color,
    pub graph2: Color,
    pub mark: Color,
}

impl Colors {
    fn new(th: &crate::theme::Theme, lk: &Look) -> Colors {
        let st: PopupStyle = th.section("popup");
        let c = |v: &Option<crate::theme::ColorRef>, d: Color| v.as_ref().map(|c| th.resolve(c).into()).unwrap_or(d);
        let dark = lk.panel.last().map(|p| p.1).unwrap_or(Color(0.0, 0.0, 0.0, 1.0));
        Colors {
            today: c(&st.today, lk.accent),
            today_text: c(&st.today_text, Color(dark.0, dark.1, dark.2, 1.0)),
            graph: c(&st.graph, lk.accent),
            graph2: c(&st.graph2, lk.dim),
            mark: c(&st.mark, lk.accent),
        }
    }
}

pub struct Popup {
    hwnd: HWND,
    kind: Option<Kind>,
    content: Option<Box<dyn Content>>,
    /// The module it belongs to (screen pixels).
    anchor: RECT,
    mon: Option<MonitorInfo>,
    surf: Option<Surface>,
    hover: Option<(f32, f32)>,
    hits: Vec<(RectF, u32)>,
    sliders: Vec<(RectF, u32)>,
    drag: Option<u32>,
    prev_fg: isize,
    /// When it was hidden: a click on the module right after closing (the click that
    /// deactivated it) must not reopen it.
    closed_at: Option<(Kind, Instant)>,
    fade: gfx::Fade,
}

unsafe extern "system" fn popup_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if let Some(r) = super::popup_message(h, m, wp, lp) {
        return r;
    }
    unsafe { DefWindowProcW(h, m, wp, lp) }
}

impl Popup {
    pub fn new() -> Option<Popup> {
        let hwnd = gfx::create_layered(w!("TesselPopup"), "Tessel — popup", Some(popup_proc), true, false)?;
        Some(Popup {
            hwnd,
            kind: None,
            content: None,
            anchor: RECT::default(),
            mon: None,
            surf: None,
            hover: None,
            hits: vec![],
            sliders: vec![],
            drag: None,
            prev_fg: 0,
            closed_at: None,
            fade: gfx::Fade::default(),
        })
    }

    pub fn visible(&self) -> bool {
        self.kind.is_some()
    }

    /// Open the popup of a module (or close it if it is the one open).
    pub fn toggle(&mut self, g: &Gfx, sys: &mut SysInfo, kind: Kind, anchor: RECT, lang: Option<&str>) {
        if self.kind == Some(kind) {
            self.hide(true);
            return;
        }
        if self.closed_at.is_some_and(|(k, t)| k == kind && t.elapsed().as_millis() < 300) {
            return;
        }
        let content: Box<dyn Content> = match kind {
            Kind::Calendar => Box::new(calendar::Calendar::new(lang.unwrap_or("en"))),
            Kind::Sound => Box::new(sound::Sound::new()),
            Kind::Network => Box::new(network::Network::new()),
            Kind::Cpu => Box::new(system::System::new(system::Focus::Cpu)),
            Kind::Memory => Box::new(system::System::new(system::Focus::Memory)),
            Kind::Gpu => Box::new(gpu::Gpu::new()),
            Kind::Notifications => Box::new(notes::Notifications::new()),
        };
        let cx = (anchor.left + anchor.right) / 2;
        let cy = (anchor.top + anchor.bottom) / 2;
        let all = monitors::enumerate();
        let inside = |m: &&MonitorInfo| m.rect.x <= cx && cx < m.rect.right() && m.rect.y <= cy && cy < m.rect.bottom();
        self.mon = all.iter().find(inside).or(all.first()).cloned();
        if !self.visible() {
            self.prev_fg = win::foreground();
        }
        self.kind = Some(kind);
        self.content = Some(content);
        self.anchor = anchor;
        self.hover = None;
        self.drag = None;
        let mut ctx = Ctx { sys };
        if let Some(c) = self.content.as_mut() {
            c.tick(&mut ctx);
        }
        let (st, _) = LauncherStyle::current();
        self.fade.start(self.hwnd, st.fade_from, st.fade_step);
        self.render(g, &ctx);
        unsafe {
            // where its module is: the e2e test clicks there (the popup may be pushed off-center)
            let _ = SetPropW(self.hwnd, w!("TesselAnchor"), Some(HANDLE(((anchor.left + anchor.right) / 2) as isize as _)));
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
            SetTimer(Some(self.hwnd), T_TICK, 1000, None);
        }
    }

    pub fn hide(&mut self, restore: bool) {
        let Some(k) = self.kind.take() else { return };
        self.closed_at = Some((k, Instant::now()));
        self.content = None;
        self.surf = None;
        self.fade.stop(self.hwnd);
        unsafe {
            let _ = KillTimer(Some(self.hwnd), T_TICK);
            let _ = ReleaseCapture();
        }
        if restore {
            super::hand_back_focus(self.hwnd, self.prev_fg);
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    fn render(&mut self, g: &Gfx, ctx: &Ctx) {
        let (Some(mon), Some(content)) = (self.mon.clone(), self.content.as_mut()) else { return };
        let (st, th) = LauncherStyle::current();
        let lk = Look::new(&st, &th, mon.dpi as f32 / 96.0);
        let col = Colors::new(&th, &lk);
        let pad = lk.px(16.0);
        let w = lk.px(content.width()).round();
        let mut measure =
            Ui { c: None, lk: &lk, col, g, x: pad, w: w - 2.0 * pad, y: pad, hover: None, hits: vec![], sliders: vec![], view_h: f32::MAX };
        content.draw(&mut measure, ctx);
        let h = (measure.y + pad).round().min(mon.work.h as f32 - lk.px(16.0));
        let (wi, hi) = (w as i32, h as i32);
        if self.surf.as_ref().map(|s| (s.w, s.h)) != Some((wi, hi)) {
            self.surf = Surface::new(g, wi, hi);
        }
        let Some(surf) = self.surf.take() else { return };
        // under a bar at the top, over a bar at the bottom; centered on the module
        let gap = lk.px(6.0) as i32;
        let below = (self.anchor.top + self.anchor.bottom) / 2 < mon.rect.y + mon.rect.h / 2;
        let y = if below { self.anchor.bottom + gap } else { self.anchor.top - gap - hi };
        let x = ((self.anchor.left + self.anchor.right) / 2 - wi / 2).clamp(mon.rect.x + gap, mon.rect.right() - wi - gap);
        let (mut hits, mut sliders) = (vec![], vec![]);
        let hover = self.hover;
        surf.present_alpha(g, self.hwnd, x, y, self.fade.alpha, |c| {
            draw_panel(c, &lk, RectF::new(0.0, 0.0, w, h));
            c.push_clip(RectF::new(0.0, 0.0, w, h));
            let mut ui = Ui { c: Some(c), lk: &lk, col, g, x: pad, w: w - 2.0 * pad, y: pad, hover, hits: vec![], sliders: vec![], view_h: h };
            content.draw(&mut ui, ctx);
            hits = std::mem::take(&mut ui.hits);
            sliders = std::mem::take(&mut ui.sliders);
            if let Some(c) = ui.c {
                c.pop_clip();
            }
        });
        self.surf = Some(surf);
        self.hits = hits;
        self.sliders = sliders;
    }

    fn hit(&self, x: f32, y: f32) -> Option<u32> {
        self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, id)| *id)
    }

    fn slide_to(&mut self, id: u32, x: f32, ctx: &mut Ctx) {
        if let Some((r, _)) = self.sliders.iter().find(|(_, i)| *i == id)
            && let Some(c) = self.content.as_mut()
        {
            c.slide(id, ((x - r.x) / r.w.max(1.0)).clamp(0.0, 1.0), ctx);
        }
    }

    pub fn on_message(&mut self, g: &Gfx, sys: &mut SysInfo, m: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        self.kind?;
        let mut ctx = Ctx { sys };
        let (x, y) = ((lp.0 & 0xffff) as i16 as f32, ((lp.0 >> 16) & 0xffff) as i16 as f32);
        match m {
            WM_MOUSEMOVE => {
                let before = self.hover.and_then(|(hx, hy)| self.hit(hx, hy));
                self.hover = Some((x, y));
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
                unsafe {
                    let _ = TrackMouseEvent(&mut t);
                }
                if let Some(id) = self.drag {
                    self.slide_to(id, x, &mut ctx);
                    self.render(g, &ctx);
                } else if self.hit(x, y) != before || self.sliders.iter().any(|(r, _)| r.contains(x, y)) {
                    self.render(g, &ctx);
                }
                Some(LRESULT(0))
            }
            0x02A3 => {
                // WM_MOUSELEAVE
                self.hover = None;
                self.render(g, &ctx);
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                if let Some(id) = self.sliders.iter().find(|(r, _)| r.inset(0.0, -4.0).contains(x, y)).map(|(_, i)| *i) {
                    self.drag = Some(id);
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                    self.slide_to(id, x, &mut ctx);
                    self.render(g, &ctx);
                } else if let Some(id) = self.hit(x, y) {
                    let reply = self.content.as_mut().map(|c| c.click(id, &mut ctx)).unwrap_or(Reply::None);
                    match reply {
                        Reply::Close => self.hide(false),
                        Reply::Redraw => self.render(g, &ctx),
                        Reply::None => {}
                    }
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                if self.drag.take().is_some() {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    self.render(g, &ctx);
                }
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let mut p = POINT { x: x as i32, y: y as i32 };
                unsafe {
                    let _ = ScreenToClient(self.hwnd, &mut p);
                }
                let up = ((wp.0 >> 16) & 0xffff) as i16 > 0;
                let id = self.hit(p.x as f32, p.y as f32);
                if self.content.as_mut().is_some_and(|c| c.wheel(id, up, &mut ctx)) {
                    self.render(g, &ctx);
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = VIRTUAL_KEY(wp.0 as u16);
                if vk == VK_ESCAPE {
                    self.hide(true);
                } else if self.content.as_mut().is_some_and(|c| c.key(vk, &mut ctx)) {
                    self.render(g, &ctx);
                }
                Some(LRESULT(0))
            }
            WM_CHAR | WM_SYSCHAR | WM_KEYUP | WM_SYSKEYUP => Some(LRESULT(0)),
            crate::frames::WM_FRAME => {
                self.fade.tick(self.hwnd);
                Some(LRESULT(0))
            }
            WM_TIMER if wp.0 == T_TICK => {
                if let Some(c) = self.content.as_mut() {
                    c.tick(&mut ctx);
                }
                self.render(g, &ctx);
                Some(LRESULT(0))
            }
            WM_ACTIVATE => {
                if (wp.0 & 0xffff) as u32 == WA_INACTIVE {
                    self.hide(false);
                }
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}
