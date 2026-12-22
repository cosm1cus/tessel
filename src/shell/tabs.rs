//! Tab strips of window groups: one small window above the tile of every group on screen.
//! The core decides where a strip is (`State::groups`); here it is drawn and clicked.
//! Click: show the tab; wheel: next / previous; middle click: close the window.
//! The look is the theme's `[groups]` section (`TabsStyle`).

use serde::Deserialize;

use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use super::gfx::{self, Align, Color, Font, Gfx, Paint, RectF, Surface};
use super::icons::Icons;
use crate::geom::Rect;
use crate::ipc::GroupState;
use crate::monitors::MonitorInfo;
use crate::theme::{ColorRef, Fill, FontSpec, Theme};
use crate::win;

/// Tab strip style: the theme's `[groups]` section / the config's `[style.groups]`. Sizes are px at 100%.
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct TabsStyle {
    /// Background of the strip (top to bottom).
    pub background: Fill,
    pub border: ColorRef,
    pub border_width: f32,
    /// Cut top corners of the strip; 0: square.
    pub cut: f32,
    /// Corner radius (if > 0, instead of cut corners).
    pub radius: f32,
    /// Around the tabs, inside the strip.
    pub padding: f32,
    /// Between the tabs.
    pub spacing: f32,
    /// Tabs share the strip equally but get no wider than this; 0: no limit.
    pub max_width: f32,
    pub tab_radius: f32,
    pub font: FontSpec,
    /// Font of the visible tab; what is not set is taken from `font`.
    pub active_font: FontSpec,
    /// Window icons; 0: none.
    pub icon_size: f32,
    pub color: ColorRef,
    pub active_color: ColorRef,
    pub active_bg: Fill,
    pub hover: ColorRef,
    /// The line under the visible tab: in the focused group and in the others.
    pub line: Fill,
    pub line_unfocused: Fill,
    pub line_height: f32,
}

impl Default for TabsStyle {
    fn default() -> Self {
        let plain = |c: &str| Fill::Even(vec![c.into()]);
        TabsStyle {
            background: Fill::Even(vec!["bg2".into(), "bg".into()]),
            border: "line".into(),
            border_width: 1.0,
            cut: 6.0,
            radius: 0.0,
            padding: 2.0,
            spacing: 2.0,
            max_width: 260.0,
            tab_radius: 0.0,
            font: FontSpec { family: "sans".into(), size: 12.0, weight: 400, italic: false },
            active_font: FontSpec::default(),
            icon_size: 14.0,
            color: "ink_dim".into(),
            active_color: "ink".into(),
            active_bg: plain("accent@0.10"),
            hover: "accent@0.06".into(),
            line: plain("accent"),
            line_unfocused: plain("line2"),
            line_height: 2.0,
        }
    }
}

/// The style with resolved colors.
#[derive(Clone, Debug)]
struct Look {
    background: Vec<(f32, Color)>,
    border: Color,
    border_width: f32,
    cut: f32,
    radius: f32,
    padding: f32,
    spacing: f32,
    max_width: f32,
    tab_radius: f32,
    font: FontSpec,
    active_font: FontSpec,
    icon_size: f32,
    color: Color,
    active_color: Color,
    active_bg: Vec<(f32, Color)>,
    hover: Color,
    line: Vec<(f32, Color)>,
    line_unfocused: Vec<(f32, Color)>,
    line_height: f32,
}

impl Look {
    fn from_theme(t: &Theme) -> Look {
        let st: TabsStyle = t.section("groups");
        let d = TabsStyle::default();
        let c = |r: &ColorRef| Color::from(t.resolve(r));
        let f = |x: &Fill| gfx::stops(&t.fill(x));
        let num = |v: f32, d: f32, max: f32| if v.is_finite() { v.clamp(0.0, max) } else { d };
        let font = t.font_or(&st.font, "sans");
        let own = &st.active_font;
        let active_font = FontSpec {
            family: if own.family.is_empty() { font.family.clone() } else { t.font_or(own, "sans").family },
            size: if own.size > 0.0 { own.size } else { font.size },
            weight: if own.weight > 0 { own.weight } else { font.weight },
            italic: own.italic || font.italic,
        };
        Look {
            background: f(&st.background),
            border: c(&st.border),
            border_width: num(st.border_width, d.border_width, 20.0),
            cut: num(st.cut, d.cut, 100.0),
            radius: num(st.radius, d.radius, 100.0),
            padding: num(st.padding, d.padding, 100.0),
            spacing: num(st.spacing, d.spacing, 100.0),
            max_width: num(st.max_width, d.max_width, 10_000.0),
            tab_radius: num(st.tab_radius, d.tab_radius, 100.0),
            font,
            active_font,
            icon_size: num(st.icon_size, d.icon_size, 64.0),
            color: c(&st.color),
            active_color: c(&st.active_color),
            active_bg: f(&st.active_bg),
            hover: c(&st.hover),
            line: f(&st.line),
            line_unfocused: f(&st.line_unfocused),
            line_height: num(st.line_height, d.line_height, 50.0),
        }
    }
}

/// Where the tabs are inside a strip `w` x `h`: equal widths, at most `max` (0: no limit).
fn tab_rects(n: usize, w: f32, h: f32, padding: f32, spacing: f32, max: f32) -> Vec<RectF> {
    if n == 0 {
        return vec![];
    }
    let room = (w - 2.0 * padding - spacing * (n as f32 - 1.0)).max(0.0) / n as f32;
    let tw = if max > 0.0 { room.min(max) } else { room };
    (0..n).map(|i| RectF::new(padding + i as f32 * (tw + spacing), padding, tw, (h - 2.0 * padding).max(0.0))).collect()
}

pub struct TabStrip {
    pub hwnd: HWND,
    pub group: GroupState,
    rect: Rect,
    /// Monitor scale the strip is drawn for.
    s: f32,
    surf: Option<Surface>,
    tabs: Vec<RectF>,
    hover: Option<usize>,
    shown: bool,
    last_sig: u64,
    look: Option<(u64, Look)>,
}

unsafe extern "system" fn tabs_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if let Some(r) = super::tabs_message(h, m, wp, lp) {
        return r;
    }
    unsafe { DefWindowProcW(h, m, wp, lp) }
}

impl TabStrip {
    /// Not topmost: a strip stays right above the window of its group, under everything that covers it.
    pub fn new(group: GroupState) -> Option<TabStrip> {
        let hwnd = gfx::create_layered(w!("TesselTabs"), "tessel tabs", Some(tabs_proc), false, true)?;
        Some(TabStrip {
            hwnd,
            group,
            rect: Rect::default(),
            s: 1.0,
            surf: None,
            tabs: vec![],
            hover: None,
            shown: false,
            last_sig: 0,
            look: None,
        })
    }

    pub fn destroy(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    pub fn hit(&self, x: i32, y: i32) -> Option<isize> {
        let i = self.tabs.iter().position(|r| r.contains(x as f32, y as f32))?;
        self.group.tabs.get(i).copied()
    }

    /// The tab `step` places from the visible one (the wheel does not wrap around).
    pub fn beside(&self, step: isize) -> Option<isize> {
        let i = self.group.tabs.iter().position(|t| *t == self.group.active)? as isize + step;
        usize::try_from(i).ok().and_then(|i| self.group.tabs.get(i)).copied()
    }

    /// The mouse is over the strip (None: it left). true: redraw.
    pub fn mouse(&mut self, pos: Option<(i32, i32)>) -> bool {
        let hover = pos.and_then(|(x, y)| self.tabs.iter().position(|r| r.contains(x as f32, y as f32)));
        std::mem::replace(&mut self.hover, hover) != hover
    }

    fn set_shown(&mut self, shown: bool) {
        if shown != self.shown {
            self.shown = shown;
            unsafe {
                let _ = ShowWindow(self.hwnd, if shown { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
        }
    }

    /// Right above the group's window in the z-order: over its neighbours, under floating windows
    /// and anything else that was put on top of the group.
    fn follow_z(&self) {
        let prev = |h: HWND| unsafe { GetWindow(h, GW_HWNDPREV) }.ok().filter(|p| !p.is_invalid());
        let above = prev(win::hwnd(self.group.active));
        let mut p = above;
        for _ in 0..6 {
            match p {
                Some(h) if h == self.hwnd => return,
                Some(h) => p = prev(h),
                None => break,
            }
        }
        // the window is the top one already, or only topmost windows are above it
        let after = above.filter(|h| !win::ex_style(win::val(*h)).contains(WS_EX_TOPMOST)).unwrap_or(HWND_TOP);
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    pub fn render(&mut self, g: &Gfx, icons: &mut Icons, mon: &MonitorInfo, focused: Option<isize>, force: bool) {
        let Some(rect) = self.group.strip else { return self.set_shown(false) };
        // F11 in a browser and the like: the window covers the monitor, tabs included
        if win::self_fullscreen(self.group.active, &mon.rect) {
            return self.set_shown(false);
        }
        let in_focus = focused == Some(self.group.active);
        let titles: Vec<String> = self.group.tabs.iter().map(|h| win::title(*h)).collect();
        let mut sig: u64 = 1469598103934665603;
        let mut mix = |v: u64| sig = (sig ^ v).wrapping_mul(1099511628211);
        for (h, t) in self.group.tabs.iter().zip(&titles) {
            mix(*h as u64);
            t.bytes().for_each(|b| mix(b as u64));
        }
        mix(self.group.active as u64);
        mix(in_focus as u64);
        mix(self.hover.map_or(999, |h| h as u64));
        for v in [rect.x, rect.y, rect.w, rect.h, mon.dpi as i32] {
            mix(v as u64);
        }
        let theme_gen = crate::theme::generation();
        mix(theme_gen);
        if force || sig != self.last_sig || !self.shown {
            self.last_sig = sig;
            self.rect = rect;
            self.s = mon.dpi as f32 / 96.0;
            if self.look.as_ref().is_none_or(|(g, _)| *g != theme_gen) {
                self.look = Some((theme_gen, Look::from_theme(&crate::theme::current())));
            }
            self.draw(g, icons, &titles, in_focus);
        }
        self.set_shown(true);
        self.follow_z();
    }

    fn draw(&mut self, g: &Gfx, icons: &mut Icons, titles: &[String], in_focus: bool) {
        let Some((_, lk)) = &self.look else { return };
        let s = self.s;
        let px = |v: f32| v * s;
        let (w, h) = (self.rect.w, self.rect.h);
        if self.surf.as_ref().is_none_or(|x| (x.w, x.h) != (w, h)) {
            self.surf = Surface::new(g, w, h);
        }
        let Some(surf) = &self.surf else { return };
        let (wf, hf) = (w as f32, h as f32);
        let tabs = tab_rects(titles.len(), wf, hf, px(lk.padding), px(lk.spacing), px(lk.max_width));
        let isz = px(lk.icon_size).min(hf);
        let pics: Vec<_> = self
            .group
            .tabs
            .iter()
            .map(|t| if isz >= 1.0 { icons.for_window(g, *t, isz.round() as i32) } else { None })
            .collect();
        let (font, active_font) = (Font::from_spec(&lk.font, s), Font::from_spec(&lk.active_font, s));
        let active = self.group.tabs.iter().position(|t| *t == self.group.active);
        let hover = self.hover;
        surf.present(g, self.hwnd, self.rect.x, self.rect.y, |c| {
            // half a pixel inside, so that the border is not cut off by the edge of the window
            let bw = px(lk.border_width);
            let r = RectF::new(0.0, 0.0, wf, hf).inset(bw / 2.0, bw / 2.0);
            let bg = gfx::paint_v(&lk.background);
            if lk.radius > 0.0 {
                c.fill_round(r, px(lk.radius), bg);
                if bw > 0.0 {
                    c.stroke_round(r, px(lk.radius), bw, Paint::Solid(lk.border));
                }
            } else {
                let cut = px(lk.cut).min(hf);
                let (x0, y0, x1, y1) = (r.x, r.y, r.right(), r.bottom());
                c.polygon(
                    &[(x0 + cut, y0), (x1 - cut, y0), (x1, y0 + cut), (x1, y1), (x0, y1), (x0, y0 + cut)],
                    Some(bg),
                    (bw > 0.0).then_some((bw, lk.border)),
                );
            }
            for (i, t) in tabs.iter().enumerate() {
                let on = active == Some(i);
                if on {
                    c.fill_round(*t, px(lk.tab_radius), gfx::paint_v(&lk.active_bg));
                } else if hover == Some(i) {
                    c.fill_round(*t, px(lk.tab_radius), Paint::Solid(lk.hover));
                }
                let side = px(8.0).min(t.w / 6.0);
                let mut x = t.x + side;
                if let Some(img) = &pics[i] {
                    // whole pixels: icons stay sharp
                    c.image(img, RectF::new(x.round(), (t.y + (t.h - isz) / 2.0).round(), isz, isz), if on { 1.0 } else { 0.7 });
                    x += isz + px(6.0);
                }
                let text = RectF::new(x, t.y, (t.right() - side - x).max(0.0), t.h);
                if text.w > px(8.0) {
                    let (f, col) = if on { (&active_font, lk.active_color) } else { (&font, lk.color) };
                    c.text(&titles[i], f, text, Paint::Solid(col), Align::Left);
                }
                if on && lk.line_height > 0.0 {
                    let lh = px(lk.line_height);
                    let line = if in_focus { &lk.line } else { &lk.line_unfocused };
                    c.fill(RectF::new(t.x, t.bottom() - lh, t.w, lh), gfx::paint_h(line));
                }
            }
        });
        self.tabs = tabs;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_share_the_strip() {
        let r = tab_rects(2, 1000.0, 26.0, 2.0, 4.0, 0.0);
        assert_eq!((r[0].x, r[0].w), (2.0, 496.0));
        assert_eq!((r[1].x, r[1].right()), (502.0, 998.0));
        assert_eq!((r[0].y, r[0].h), (2.0, 22.0));
        // no wider than the limit, from the left
        let r = tab_rects(2, 1000.0, 26.0, 2.0, 4.0, 200.0);
        assert_eq!((r[1].x, r[1].w), (206.0, 200.0));
        assert!(tab_rects(0, 1000.0, 26.0, 2.0, 4.0, 200.0).is_empty());
        // more tabs than room: nothing negative
        assert!(tab_rects(50, 60.0, 26.0, 2.0, 4.0, 200.0).iter().all(|r| r.w >= 0.0));
    }

    #[test]
    fn the_active_font_falls_back_to_the_font() {
        let mut t = Theme::builtin();
        t.sections = toml::from_str("[groups]\nfont = { family = \"mono\", size = 15 }\nactive_font = { weight = 700 }").unwrap();
        let l = Look::from_theme(&t);
        assert_eq!((l.active_font.family.as_str(), l.active_font.size, l.active_font.weight), ("Geist Mono", 15.0, 700));
        assert_eq!(l.font.size, 15.0);
    }

    #[test]
    fn the_wheel_stops_at_the_ends() {
        let g = GroupState { id: 1, ws: 1, tabs: vec![10, 20, 30], active: 20, strip: None };
        let mut t = TabStrip {
            hwnd: HWND::default(),
            group: g,
            rect: Rect::default(),
            s: 1.0,
            surf: None,
            tabs: vec![],
            hover: None,
            shown: false,
            last_sig: 0,
            look: None,
        };
        assert_eq!((t.beside(-1), t.beside(1)), (Some(10), Some(30)));
        t.group.active = 30;
        assert_eq!(t.beside(1), None);
        t.group.active = 10;
        assert_eq!(t.beside(-1), None);
    }
}
